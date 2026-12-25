use solverforge_core::domain::PlanningSolution;
use solverforge_core::fast_hash::FastMap;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::ScalarAssignmentBinding;
use crate::phase::control::GENERATION_POLL_INTERVAL;

pub(super) fn required_entities_by_scarcity<S, ShouldStop>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    options: super::assignment_candidate::ScalarAssignmentMoveOptions,
    should_stop: &mut ShouldStop,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
    ShouldStop: FnMut() -> bool,
{
    let mut entities = Vec::new();
    let mut values = Vec::new();
    for entity_index in 0..group.entity_count(solution) {
        if should_stop() {
            return None;
        }
        if !state.is_required(entity_index) || state.current_value(entity_index).is_some() {
            continue;
        }
        group.candidate_values_into(
            solution,
            entity_index,
            options.value_candidate_limit,
            &mut values,
        );
        let candidate_count = if options.rank_support {
            // Count distinct direct placements at this construction boundary.
            // No direct support does not rule out a later augmenting path.
            values.dedup();
            let mut count = 0;
            for (i, &value) in values.iter().enumerate() {
                if i.is_multiple_of(GENERATION_POLL_INTERVAL) && should_stop() {
                    return None;
                }
                if state.assignment_feasible_after_edits(
                    group,
                    solution,
                    &[(entity_index, Some(value))],
                ) {
                    count += 1;
                }
            }
            if count == 0 {
                usize::MAX
            } else {
                count
            }
        } else {
            values.len()
        };
        if should_stop() {
            return None;
        }
        entities.push((
            candidate_count,
            group.entity_order_key(solution, entity_index),
            entity_index,
        ));
    }
    entities.sort_unstable();
    if should_stop() {
        return None;
    }
    Some(
        entities
            .into_iter()
            .map(|(_, _, entity_index)| entity_index)
            .collect(),
    )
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
    ShouldStop: FnMut() -> bool,
{
    let mut degrees = FastMap::default();
    let mut processed_edges = 0usize;
    let mut values = Vec::new();
    for entity_index in entities {
        if should_stop() {
            return None;
        }
        group.candidate_values_into(solution, *entity_index, value_candidate_limit, &mut values);
        for value in values.iter().copied() {
            *degrees.entry(value).or_insert(0) += 1;
            processed_edges += 1;
            if processed_edges.is_multiple_of(GENERATION_POLL_INTERVAL) && should_stop() {
                return None;
            }
        }
    }
    if should_stop() {
        return None;
    }
    Some(degrees)
}

pub(super) fn sort_values_by_required_scarcity<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    entity_index: usize,
    degrees: &FastMap<usize, usize>,
    values: &mut [usize],
) {
    values.sort_by_key(|value| {
        (
            degrees.get(value).copied().unwrap_or(usize::MAX),
            group.value_order_key(solution, entity_index, *value),
            *value,
        )
    });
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
        if stop() {
            return None;
        }
        group.candidate_values_into(solution, row, limit, &mut values);
        // Binding orders by (declared priority, value), so duplicates are adjacent.
        values.dedup();
        for (i, &value) in values.iter().enumerate() {
            if i.is_multiple_of(GENERATION_POLL_INTERVAL) && stop() {
                return None;
            }
            if let Some(w) = work.ledger() {
                w.meter.probes += 1;
            }
            if state.current_value(row) != Some(value)
                && group.value_is_legal(solution, row, Some(value))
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
