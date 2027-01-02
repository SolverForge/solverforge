use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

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
    let mut entities = BinaryHeap::new();
    for row in 0..group.entity_count(solution) {
        if should_stop.poll() {
            return None;
        }
        if !state.is_required(row) || state.current_value(row).is_some() {
            continue;
        }
        should_stop.probe();
        let values = group
            .target
            .candidates(solution, row, options.value_candidate_limit);
        let mut count = values.len();
        if let Some(degrees) = degrees.as_deref_mut() {
            // Count every occurrence in the provider prefix, before checking legality.
            if let Some(range) = values.as_range() {
                count_edges(range.start..range.end, degrees, should_stop)?;
            } else {
                let slice = values.as_slice().expect("non-range candidates are a slice");
                count_edges(slice.iter().copied(), degrees, should_stop)?;
            }
        }
        if options.rank_support {
            let legal = group.target.legal_slice(solution, row);
            if legal.is_some() {
                should_stop.probe();
            }
            if count != 0 && should_stop.poll() {
                return None;
            }
            let mut scan = Scan::<_, GENERATION_POLL_INTERVAL>::new(should_stop);
            let mut supported = 0;
            let mut visit =
                |value,
                 allowed: Option<bool>,
                 scan: &mut Scan<'_, ShouldStop, GENERATION_POLL_INTERVAL>| {
                    if allowed
                        .unwrap_or_else(|| scan.probes().legal(group, solution, row, Some(value)))
                        && direct_support(group, solution, state, row, value, scan)?
                    {
                        supported += 1;
                    }
                    Some(())
                };
            if let Some(slice) = values.as_slice() {
                visit_distinct(slice, legal, &mut scan, &mut visit)?;
            } else {
                for value in values {
                    if scan.poll() {
                        return None;
                    }
                    visit(value, None, &mut scan)?;
                }
            }
            // Blocked rows wait for rematching after all directly supported rows.
            count = if supported == 0 {
                usize::MAX
            } else {
                supported
            };
        }
        if should_stop.poll() {
            return None;
        }
        entities.push(Reverse((count, group.entity_order_key(solution, row), row)));
    }
    let mut rows = Vec::with_capacity(entities.len());
    while let Some(Reverse((_, _, row))) = entities.pop() {
        rows.push(row);
        if rows.len().is_multiple_of(GENERATION_POLL_INTERVAL) && should_stop.poll() {
            return None;
        }
    }
    if should_stop.poll() {
        return None;
    }
    Some(rows)
}

fn count_edges(
    values: impl Iterator<Item = usize>,
    degrees: &mut FastMap<usize, usize>,
    stop: &mut impl Discovery,
) -> Option<()> {
    for (i, value) in values.enumerate() {
        if i.is_multiple_of(GENERATION_POLL_INTERVAL) && stop.poll() {
            return None;
        }
        *degrees.entry(value).or_default() += 1;
    }
    Some(())
}

// A borrowed prefix needs no domain lookup. For independent providers, index
// only the candidate prefix and mark its legal members in one domain pass.
fn visit_distinct<D: Discovery>(
    values: &[usize],
    legal: Option<&[usize]>,
    scan: &mut D,
    mut visit: impl FnMut(usize, Option<bool>, &mut D) -> Option<()>,
) -> Option<()> {
    if values.is_empty() {
        return Some(());
    }
    let shared = legal
        .is_some_and(|domain| values.len() <= domain.len() && values.as_ptr() == domain.as_ptr());
    if shared || legal.is_none() {
        let mut ordered = true;
        for pair in values.windows(2) {
            if scan.poll() {
                return None;
            }
            if pair[0] > pair[1] {
                ordered = false;
                break;
            }
        }
        if ordered {
            let mut previous = None;
            for &value in values {
                if scan.poll() {
                    return None;
                }
                if previous != Some(value) {
                    visit(value, shared.then_some(true), scan)?;
                    previous = Some(value);
                }
            }
            return Some(());
        }
    }
    let mut distinct = BTreeMap::new();
    for &value in values {
        if scan.poll() {
            return None;
        }
        distinct.insert(value, shared);
    }
    if let Some(domain) = legal.filter(|_| !shared) {
        let mut missing = distinct.len();
        for value in domain {
            if scan.poll() {
                return None;
            }
            if let Some(allowed) = distinct.get_mut(value).filter(|allowed| !**allowed) {
                *allowed = true;
                missing -= 1;
                if missing == 0 {
                    break;
                }
            }
        }
    }
    for (value, allowed) in distinct {
        if scan.poll() {
            return None;
        }
        visit(value, legal.map(|_| allowed), scan)?;
    }
    Some(())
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
    arrival_edges_allowed(group, solution, state, row, value, |left, right| {
        if stop_edge.poll() {
            return None;
        }
        Some(
            stop_edge
                .probes()
                .edge_allowed(group, solution, left, value, right, value),
        )
    })
}

// The row must not already hold `value`. Leaving another value cannot change
// these edges, so assigned and unassigned arrivals share the same check.
fn arrival_edges_allowed<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    row: usize,
    value: usize,
    edge_allowed: impl FnMut(usize, usize) -> Option<bool>,
) -> Option<bool> {
    debug_assert!(state.current_value(row) != Some(value));
    if !group.has_assignment_rule() {
        return Some(true);
    }
    let Some(seq) = group.sequence_key(solution, row, value) else {
        return Some(true);
    };
    slot_edges_allowed(
        state,
        value,
        seq,
        || {
            state
                .sequence_members(value, seq)
                .iter()
                .copied()
                .chain(std::iter::once(row))
        },
        edge_allowed,
    )
}

// The final overlay checks both touched slots. A departure can leave a
// conflicting edge between a surviving peer and the adjacent slot.
fn departure_edges_allowed<S>(
    group: &ScalarAssignmentBinding<S>,
    state: &ScalarAssignmentState,
    row: usize,
    mut edge_allowed: impl FnMut(usize, usize, usize) -> Option<bool>,
) -> Option<bool> {
    if !group.has_assignment_rule() {
        return Some(true);
    }
    let (Some(value), Some(seq)) = (state.current_value(row), state.recorded_sequence_key(row))
    else {
        return Some(true);
    };
    let peers = state.sequence_members(value, seq);
    if peers.len() <= 1 {
        return Some(true);
    }
    slot_edges_allowed(
        state,
        value,
        seq,
        || peers.iter().copied().filter(|&peer| peer != row),
        |left, right| edge_allowed(left, value, right),
    )
}

fn slot_edges_allowed<I: Iterator<Item = usize>>(
    state: &ScalarAssignmentState,
    value: usize,
    seq: usize,
    peers: impl Fn() -> I,
    mut edge_allowed: impl FnMut(usize, usize) -> Option<bool>,
) -> Option<bool> {
    // A single value can connect two arbitrarily large sequence slots.
    // Propagate cancellation separately from infeasibility to discard the rank.
    for other in super::assignment_state::adjacent_sequences(seq) {
        for &neighbor in state.sequence_members(value, other) {
            for peer in peers() {
                let (left, right) = if other < seq {
                    (neighbor, peer)
                } else {
                    (peer, neighbor)
                };
                if !edge_allowed(left, right)? {
                    return Some(false);
                }
            }
        }
    }
    Some(true)
}

// Only assigned rows are displaced into the unread suffix. Until the
// scan crosses the cursor, all swaps stay before its original boundary.
// Once crossed, the compacted boundary is valid even on interruption.
pub(super) fn retain_unassigned(
    rows: &mut Vec<usize>,
    cursor: &mut usize,
    state: &ScalarAssignmentState,
    stop: &mut impl Discovery,
) -> Option<()> {
    let boundary = *cursor;
    let mut write = 0;
    for read in 0..rows.len() {
        if read == boundary {
            *cursor = write;
        }
        if read != 0 && read.is_multiple_of(GENERATION_POLL_INTERVAL) && stop.poll() {
            return None;
        }
        if state.current_value(rows[read]).is_none() {
            rows.swap(write, read);
            write += 1;
        }
    }
    *cursor = (*cursor).min(write);
    rows.truncate(write);
    Some(())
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
    for &row in entities {
        if should_stop.poll() {
            return None;
        }
        should_stop.probe();
        for value in group
            .target
            .candidates(solution, row, value_candidate_limit)
        {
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

// Count distinct movable rows with direct domain, capacity and edge support.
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
    let mut edges = 0usize;
    for &row in rows {
        if stop() || work.stopped() {
            return None;
        }
        if let Some(cost) = work.meter() {
            cost.probes += 1;
        }
        let values = group.path_alternatives(solution, row, limit, || stop() || work.stopped())?;
        let mut departure_checked = false;
        // Poll on raw alternatives: a single duplicate run may span the domain.
        let mut previous = None;
        for (i, value) in values.enumerate() {
            if i.is_multiple_of(GENERATION_POLL_INTERVAL) && (stop() || work.stopped()) {
                return None;
            }
            if previous == Some(value) {
                continue;
            }
            previous = Some(value);
            if state.current_value(row) == Some(value) {
                continue;
            }
            if let Some(cost) = work.meter() {
                cost.probes += 1;
            }
            let legal = if let Some(domain) = group.target.legal_slice(solution, row) {
                let mut found = false;
                for chunk in domain.chunks(GENERATION_POLL_INTERVAL) {
                    if stop() || work.stopped() {
                        return None;
                    }
                    if chunk.contains(&value) {
                        found = true;
                        break;
                    }
                }
                found
            } else {
                group.value_is_legal(solution, row, Some(value))
            };
            if !legal
                || group.capacity_key(solution, row, value).is_some_and(|key| {
                    state
                        .capacity_occupants(key)
                        .iter()
                        .any(|&other| other != row)
                })
            {
                continue;
            }
            let mut allowed = |left, target, right| {
                edges += 1;
                if edges.is_multiple_of(GENERATION_POLL_INTERVAL) && (stop() || work.stopped()) {
                    return None;
                }
                if let Some(cost) = work.meter() {
                    cost.probes += 1;
                }
                Some(group.assignment_edge_allowed(solution, left, target, right, target))
            };
            // Every alternative leaves the same source slot. A blocked departure
            // rules out direct support, not a later compound repair.
            if !departure_checked {
                if !departure_edges_allowed(group, state, row, &mut allowed)? {
                    break;
                }
                departure_checked = true;
            }
            if arrival_edges_allowed(group, solution, state, row, value, |left, right| {
                allowed(left, value, right)
            })? {
                *support.entry(value).or_default() += 1;
            }
        }
    }
    Some(support)
}

#[cfg(test)]
mod tests;
