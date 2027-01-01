use super::assignment_stream::{Discovery, Scan};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::fast_hash::FastMap;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::ScalarAssignmentBinding;
use crate::phase::control::GENERATION_POLL_INTERVAL;

pub(super) fn required_entities_by_scarcity<S, ShouldStop>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    options: super::assignment_candidate::ScalarAssignmentMoveOptions,
    mut degrees: Option<&mut FastMap<usize, usize>>,
    should_stop: &mut ShouldStop,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
    ShouldStop: Discovery,
{
    let mut entities = Vec::new();
    let mut values = Vec::new();
    for entity_index in 0..group.entity_count(solution) {
        if should_stop.poll() {
            return None;
        }
        if !state.is_required(entity_index) || state.current_value(entity_index).is_some() {
            continue;
        }
        values.clear();
        should_stop.probe();
        group.target.extend_candidate_values(
            solution,
            entity_index,
            options.value_candidate_limit,
            &mut values,
        );
        if let Some(degrees) = degrees.as_deref_mut() {
            for (i, &v) in values.iter().enumerate() {
                if i.is_multiple_of(GENERATION_POLL_INTERVAL) && should_stop.poll() {
                    return None;
                }
                *degrees.entry(v).or_default() += 1;
            }
        }
        let candidate_count = if options.rank_support {
            // Degrees count the original edges; direct support counts distinct values.
            values.sort_unstable();
            values.dedup();
            let legal = group.target.legal_slice(solution, entity_index);
            if legal.is_some() {
                should_stop.probe();
            }
            let all_legal = legal == Some(values.as_slice());
            let mut count = 0;
            let mut edges = Scan::<_, GENERATION_POLL_INTERVAL>::new(should_stop);
            for (i, &value) in values.iter().enumerate() {
                if i.is_multiple_of(GENERATION_POLL_INTERVAL) && edges.control.poll() {
                    return None;
                }
                if (all_legal
                    || legal.map_or_else(
                        || {
                            edges
                                .probes()
                                .legal(group, solution, entity_index, Some(value))
                        },
                        |domain| domain.contains(&value),
                    ))
                    && direct_support(group, solution, state, entity_index, value, &mut edges)?
                {
                    count += 1;
                }
            }
            // Blocked rows wait for rematching after all directly supported rows.
            if count == 0 {
                usize::MAX
            } else {
                count
            }
        } else {
            values.len()
        };
        if should_stop.poll() {
            return None;
        }
        entities.push((
            candidate_count,
            group.entity_order_key(solution, entity_index),
            entity_index,
        ));
    }
    entities.sort_unstable();
    if should_stop.poll() {
        return None;
    }
    Some(
        entities
            .into_iter()
            .map(|(_, _, entity_index)| entity_index)
            .collect(),
    )
}

// Only for an unassigned row and a legal value. A single arrival cannot
// remove capacity or sequence members. Check the same incident edges as
// the edit overlay, including pre-existing peers sharing the arrival slot.
pub(super) fn direct_support<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    row: usize,
    value: usize,
    stop_edge: &mut impl Discovery,
) -> Option<bool> {
    debug_assert!(state.current_value(row).is_none());
    if group
        .capacity_key(solution, row, value)
        .is_some_and(|key| !state.capacity_occupants(key).is_empty())
    {
        return Some(false);
    }
    if !group.has_assignment_rule() {
        return Some(true);
    }
    let Some(seq) = group.sequence_key(solution, row, value) else {
        return Some(true);
    };
    // A single value can connect two arbitrarily large sequence slots.
    // Propagate cancellation separately from infeasibility to discard the rank.
    for other in super::assignment_state::adjacent_sequences(seq) {
        for &neighbor in state.sequence_members(value, other) {
            for peer in state
                .sequence_members(value, seq)
                .iter()
                .copied()
                .chain(std::iter::once(row))
            {
                if stop_edge.poll() {
                    return None;
                }
                let (left, right) = if other < seq {
                    (neighbor, peer)
                } else {
                    (peer, neighbor)
                };
                if !stop_edge
                    .probes()
                    .edge_allowed(group, solution, left, value, right, value)
                {
                    return Some(false);
                }
            }
        }
    }
    Some(true)
}

pub(super) fn required_value_degrees<S, ShouldStop>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    entities: &[usize],
    value_candidate_limit: Option<usize>,
    should_stop: &mut ShouldStop,
) -> Option<FastMap<usize, usize>>
where
    S: PlanningSolution,
    ShouldStop: Discovery,
{
    let mut degrees = FastMap::default();
    let mut processed_edges = 0usize;
    let mut values = Vec::new();
    for entity_index in entities {
        if should_stop.poll() {
            return None;
        }
        values.clear();
        should_stop.probe();
        group.target.extend_candidate_values(
            solution,
            *entity_index,
            value_candidate_limit,
            &mut values,
        );
        for value in values.iter().copied() {
            *degrees.entry(value).or_insert(0) += 1;
            processed_edges += 1;
            if processed_edges.is_multiple_of(GENERATION_POLL_INTERVAL) && should_stop.poll() {
                return None;
            }
        }
    }
    if should_stop.poll() {
        return None;
    }
    Some(degrees)
}

pub(super) fn sort_values_by_required_scarcity(
    degrees: &FastMap<usize, usize>,
    values: &mut [usize],
) {
    values.sort_by_key(|value| degrees.get(value).copied().unwrap_or(usize::MAX));
}
// Count distinct movable rows with direct domain and capacity support.
// A zero count is not exclusion: a displacement can still free the value.
pub(super) fn available_support<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    rows: &[usize],
    limit: Option<usize>,
    work: &mut impl crate::stats::choice::Observe,
    stop: &mut impl FnMut() -> bool,
) -> Option<FastMap<usize, usize>> {
    let mut support = FastMap::default();
    let mut values = Vec::new();
    for &row in rows {
        if stop() || work.stopped() {
            return None;
        }
        if let Some(cost) = work.meter() {
            cost.probes += 1;
        }
        group.candidate_values_into(solution, row, limit, &mut values);
        // Binding orders by (declared priority, value), so duplicates are adjacent.
        values.dedup();
        for (i, &value) in values.iter().enumerate() {
            if i.is_multiple_of(GENERATION_POLL_INTERVAL) && (stop() || work.stopped()) {
                return None;
            }
            if state.current_value(row) == Some(value) {
                continue;
            }
            if let Some(cost) = work.meter() {
                cost.probes += 1;
            }
            if group.value_is_legal(solution, row, Some(value))
                && group.capacity_key(solution, row, value).is_none_or(|key| {
                    state
                        .capacity_occupants(key)
                        .iter()
                        .all(|&other| other == row)
                })
            {
                *support.entry(value).or_default() += 1;
            }
        }
    }
    Some(support)
}
