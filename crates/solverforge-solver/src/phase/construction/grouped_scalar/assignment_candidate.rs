use crate::builder::ScalarAssignmentBinding;

mod key;
pub(super) use key::AssignmentMoveKey;

pub(super) fn normalized_move_key<S>(
    candidate: &crate::heuristic::r#move::CompoundScalarMove<S>,
) -> AssignmentMoveKey {
    AssignmentMoveKey::new(candidate.edits().iter().map(|edit| {
        (
            edit.descriptor_index,
            edit.entity_index,
            edit.variable_index,
            edit.to_value,
        )
    }))
}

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
    let mut entities = Vec::new();
    for row in 0..group.entity_count(solution) {
        check_chunk(row, stop)?;
        if predicate(row) {
            entities.push(row);
        }
    }
    if stop() {
        return None;
    }
    entities.sort_by_key(|entity_index| {
        (
            group.entity_order_key(solution, *entity_index),
            *entity_index,
        )
    });
    Some(entities)
}

pub(super) fn order_candidates<T>(candidates: &mut [T], options: ScalarAssignmentMoveOptions) {
    if !candidates.is_empty() {
        let len = candidates.len();
        candidates.rotate_left(options.entity_offset % len);
    }
}

pub(super) fn check_chunk(row: usize, should_stop: &mut impl FnMut() -> bool) -> Option<()> {
    if row.is_multiple_of(crate::phase::control::GENERATION_POLL_INTERVAL) && should_stop() {
        return None;
    }
    Some(())
}

pub(super) fn assigned_entities_by_position<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &super::assignment_state::ScalarAssignmentState,
    should_stop: &mut impl FnMut() -> bool,
) -> Option<Vec<usize>> {
    let mut entities = Vec::new();
    for row in 0..group.entity_count(solution) {
        check_chunk(row, should_stop)?;
        if state.current_value(row).is_some() {
            entities.push(row);
        }
    }
    if should_stop() {
        return None;
    }
    entities.sort_by_key(|entity_index| {
        (
            group.position_key(solution, *entity_index),
            group.entity_order_key(solution, *entity_index),
            *entity_index,
        )
    });
    Some(entities)
}
