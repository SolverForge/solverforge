use super::assignment_stream::Discovery;
use crate::builder::ScalarAssignmentBinding;
use crate::phase::control::{sort_observed, GENERATION_POLL_INTERVAL};

mod key;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use key::{normalized_move_key, AssignmentMoveKey};
pub(super) use key::{AssignmentMoveIndex, PrefixScan};

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScalarAssignmentMoveOptions {
    pub(crate) value_candidate_limit: Option<usize>,
    pub(crate) max_moves: usize,
    pub(crate) max_depth: usize,
    pub(crate) max_rematch_size: usize,
    pub(crate) entity_offset: usize,
    pub(crate) required_scarcity_ordering: bool,
    pub(crate) rank_support: bool,
}

impl ScalarAssignmentMoveOptions {
    pub(crate) fn for_construction(limits: crate::builder::ScalarGroupLimits) -> Self {
        Self {
            value_candidate_limit: limits.value_candidate_limit,
            max_moves: limits.group_candidate_limit.unwrap_or(usize::MAX),
            max_depth: limits.max_augmenting_depth.unwrap_or(3),
            max_rematch_size: limits.max_rematch_size.unwrap_or(4).max(2),
            entity_offset: 0,
            required_scarcity_ordering: true,
            rank_support: false,
        }
    }

    pub(crate) fn for_selector(
        limits: crate::builder::ScalarGroupLimits,
        value_candidate_limit: Option<usize>,
        max_moves_per_step: usize,
        entity_offset: usize,
    ) -> Self {
        Self {
            value_candidate_limit: value_candidate_limit.or(limits.value_candidate_limit),
            max_moves: max_moves_per_step,
            max_depth: limits.max_augmenting_depth.unwrap_or(3),
            max_rematch_size: limits.max_rematch_size.unwrap_or(4).max(2),
            entity_offset,
            required_scarcity_ordering: true,
            rank_support: false,
        }
    }

    pub(crate) fn with_max_moves(mut self, max_moves: usize) -> Self {
        self.max_moves = max_moves;
        self
    }
}

#[derive(Clone, Copy)]
pub(super) struct AssignmentMoveIntent {
    pub(super) allow_optional_displacement: bool,
    pub(super) reason: &'static str,
}

impl AssignmentMoveIntent {
    pub(super) const fn required() -> Self {
        Self {
            allow_optional_displacement: true,
            reason: "scalar_assignment_required",
        }
    }

    pub(super) const fn optional() -> Self {
        Self {
            allow_optional_displacement: false,
            reason: "scalar_assignment_optional",
        }
    }

    pub(super) const fn capacity_repair() -> Self {
        Self {
            allow_optional_displacement: true,
            reason: "scalar_assignment_capacity_repair",
        }
    }

    pub(super) const fn reassignment() -> Self {
        Self {
            allow_optional_displacement: true,
            reason: "scalar_assignment_reassignment",
        }
    }
}

pub(crate) fn remaining_required_count<S>(group: &ScalarAssignmentBinding<S>, solution: &S) -> u64 {
    group.remaining_required_count(solution)
}

pub(super) fn ordered_entities<S, F>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    mut predicate: F,
    stop: &mut impl FnMut() -> bool,
) -> Option<Vec<usize>>
where
    F: FnMut(usize) -> bool,
{
    let mut ranked = Vec::new();
    for row in 0..group.entity_count(solution) {
        check_chunk(row, stop)?;
        if predicate(row) {
            ranked.push((group.entity_order_key(solution, row), row));
        }
    }
    if stop() {
        return None;
    }
    sort_observed(&mut ranked, Ord::cmp, &mut *stop)?;
    let mut entities = Vec::with_capacity(ranked.len());
    for (index, (_, row)) in ranked.into_iter().enumerate() {
        check_chunk(index, stop)?;
        entities.push(row);
    }
    Some(entities)
}

#[cfg(test)]
pub(super) fn order_candidates<T>(candidates: &mut [T], options: ScalarAssignmentMoveOptions) {
    if !candidates.is_empty() {
        let len = candidates.len();
        candidates.rotate_left(options.entity_offset % len);
    }
}

pub(super) fn check_chunk(row: usize, should_stop: &mut impl Discovery) -> Option<()> {
    if row.is_multiple_of(GENERATION_POLL_INTERVAL) && should_stop.poll() {
        return None;
    }
    Some(())
}

// The pair/cycle walks use one order. Revalidate arbitrary callbacks on
// the first open of each step, but keep the permutation when the keys match.
type PositionKey = (Option<i64>, Option<i64>);

#[derive(Default)]
pub(super) struct PositionOrder {
    pub(super) ready: bool,
    keys: Vec<Option<PositionKey>>,
    pub(super) entities: Vec<usize>,
    rotation: usize,
    #[cfg(test)]
    pub(super) sorts: usize,
}

pub(super) fn rotate_positions(
    rows: &mut [usize],
    offset: usize,
    stop: &mut impl Discovery,
) -> Option<()> {
    if rows.is_empty() || offset == 0 {
        return Some(());
    }
    let left = offset % rows.len();
    if left == 0 {
        return Some(());
    }
    if rows.len() <= GENERATION_POLL_INTERVAL {
        rows.rotate_left(left);
        return Some(());
    }
    // Reverse each half, then the whole slice, bounding work between polls.
    let len = rows.len();
    for range in [0..left, left..len, 0..len] {
        let part = &mut rows[range];
        for i in 0..part.len() / 2 {
            check_chunk(i, stop)?;
            part.swap(i, part.len() - 1 - i);
        }
    }
    Some(())
}

impl super::assignment_state::ScalarAssignmentState {
    pub(super) fn position_order<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        options: ScalarAssignmentMoveOptions,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<&[usize]> {
        // Keep even a cached order private until rotation has completed.
        let mut order = self.positions.take().unwrap_or_default();
        if !order.ready {
            let n = self.row_count();
            let mut changed = order.keys.len() != n;
            order.keys.truncate(n);
            order.keys.reserve(n - order.keys.len());
            for row in 0..n {
                check_chunk(row, stop)?;
                let key = self.current_value(row).map(|_| {
                    (
                        group.position_key(solution, row),
                        group.entity_order_key(solution, row),
                    )
                });
                if let Some(old) = order.keys.get_mut(row) {
                    changed |= *old != key;
                    *old = key;
                } else {
                    order.keys.push(key);
                }
            }
            if stop() {
                return None;
            }
            if changed {
                order.entities.clear();
                let keys = &order.keys;
                for (row, key) in keys.iter().enumerate() {
                    check_chunk(row, stop)?;
                    if key.is_some() {
                        order.entities.push(row);
                    }
                }
                sort_observed(
                    &mut order.entities,
                    |&a, &b| keys[a].cmp(&keys[b]).then(a.cmp(&b)),
                    &mut *stop,
                )?;
                #[cfg(test)]
                {
                    order.sorts += 1;
                }
                order.rotation = 0;
            }
            order.ready = true;
        }
        if !order.entities.is_empty() {
            let rotation = options.entity_offset % order.entities.len();
            if rotation != order.rotation {
                let left = if rotation > order.rotation {
                    rotation - order.rotation
                } else {
                    order.entities.len() - (order.rotation - rotation)
                };
                rotate_positions(&mut order.entities, left, stop)?;
                order.rotation = rotation;
            }
        }
        Some(&self.positions.insert(order).entities)
    }

    pub(super) fn position_rows(&self) -> &[usize] {
        &self.positions.as_ref().unwrap().entities
    }
}
