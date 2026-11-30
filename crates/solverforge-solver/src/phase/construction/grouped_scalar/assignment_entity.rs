use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::{
    order_candidates, ordered_entities, AssignmentMoveIntent, ScalarAssignmentMoveOptions,
};
use super::assignment_path::{
    assignment_move_for_entity_value, move_from_edits, AssignmentRequest,
};
use super::assignment_scarcity::sort_values_by_required_scarcity;
use super::assignment_state::{CapacityConflict, ScalarAssignmentState};
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use crate::planning::ScalarEdit;
use solverforge_core::fast_hash::{FastMap, FastSet};

pub(super) struct EntityValueCursor {
    pub(super) entities: Vec<usize>,
    pub(super) entity_pos: usize,
    pub(super) values: Vec<usize>,
    pub(super) value_pos: usize,
    pub(super) value_degrees: FastMap<usize, usize>,
    pub(super) options: ScalarAssignmentMoveOptions,
    pub(super) kind: AssignmentMoveKind,
    /* Required rows try every value directly (search depth 0) before any
    value with augmenting rematches, so a row with a free value never pays
    for a rematch search. False during the direct pass. */
    pub(super) augmenting: bool,
}

impl EntityValueCursor {
    pub(super) fn next<S, ShouldStop>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        edits: &mut Vec<ScalarEdit<S>>,
        should_stop: &mut ShouldStop,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
        ShouldStop: FnMut() -> bool,
    {
        let intent = self.kind.intent();
        while self.entity_pos < self.entities.len() {
            if should_stop() {
                return None;
            }
            let entity_index = self.entities[self.entity_pos];
            if self.kind == AssignmentMoveKind::Required
                && state.current_value(entity_index).is_some()
            {
                self.entity_pos += 1;
                self.values.clear();
                self.value_pos = 0;
                self.augmenting = false;
                continue;
            }
            if self.values.is_empty() {
                group.candidate_values_into(
                    solution,
                    entity_index,
                    self.options.value_candidate_limit,
                    &mut self.values,
                );
                if self.kind == AssignmentMoveKind::Required
                    && self.options.required_scarcity_ordering
                {
                    sort_values_by_required_scarcity(
                        group,
                        solution,
                        entity_index,
                        &self.value_degrees,
                        &mut self.values,
                    );
                } else {
                    state.sort_values_by_target_pressure(
                        group,
                        solution,
                        entity_index,
                        &mut self.values,
                    );
                }
                self.value_pos = 0;
            }
            while self.value_pos < self.values.len() {
                let value = self.values[self.value_pos];
                let candidate = assignment_move_for_entity_value(
                    group,
                    solution,
                    state,
                    AssignmentRequest::root(entity_index, value, self.request_depth()),
                    self.options,
                    intent,
                    edits,
                    should_stop,
                );
                if should_stop() {
                    return None;
                }
                self.value_pos += 1;
                if let Some(mov) = candidate {
                    return Some(mov);
                }
            }
            if self.kind == AssignmentMoveKind::Required
                && !self.augmenting
                && self.options.max_depth > 0
            {
                self.augmenting = true;
                self.value_pos = 0;
                continue;
            }
            self.entity_pos += 1;
            self.values.clear();
            self.value_pos = 0;
            self.augmenting = false;
        }
        None
    }

    fn request_depth(&self) -> usize {
        if self.kind == AssignmentMoveKind::Required && !self.augmenting {
            0
        } else {
            self.options.max_depth
        }
    }

    /* Carries the cursor past a finished placement: generation moves past
    `placed` and restarts the value list of the row it stands on, whose
    candidates were built before the placement was committed. */
    pub(super) fn resume_after_placement(&mut self, placed: usize) {
        if self.entities.get(self.entity_pos) == Some(&placed) {
            self.entity_pos += 1;
        }
        self.values.clear();
        self.value_pos = 0;
        self.augmenting = false;
    }

    /* Drops a newly assigned required row from the value degrees, so the
    degrees keep counting only the rows that still need a value. */
    pub(super) fn retire_required_row<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity_index: usize,
        values: &mut Vec<usize>,
    ) {
        if self.value_degrees.is_empty() {
            return;
        }
        group.candidate_values_into(
            solution,
            entity_index,
            self.options.value_candidate_limit,
            values,
        );
        for value in values.iter() {
            if let Some(degree) = self.value_degrees.get_mut(value) {
                *degree -= 1;
                if *degree == 0 {
                    self.value_degrees.remove(value);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AssignmentMoveKind {
    Required,
    Optional,
    CapacityRepair,
    Reassignment,
}

impl AssignmentMoveKind {
    fn intent(self) -> AssignmentMoveIntent {
        match self {
            Self::Required => AssignmentMoveIntent::required(),
            Self::Optional => AssignmentMoveIntent::optional(),
            Self::CapacityRepair => AssignmentMoveIntent::capacity_repair(),
            Self::Reassignment => AssignmentMoveIntent::reassignment(),
        }
    }
}

pub(super) struct CapacityCursor {
    conflicts: Vec<CapacityConflict>,
    conflict_pos: usize,
    occupant_pos: usize,
    seen_entities: FastSet<usize>,
    repair_cursor: Option<EntityValueCursor>,
    options: ScalarAssignmentMoveOptions,
}

impl CapacityCursor {
    pub(super) fn new<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
    ) -> Self {
        Self {
            conflicts: state.capacity_conflicts(group, solution),
            conflict_pos: 0,
            occupant_pos: 0,
            seen_entities: FastSet::default(),
            repair_cursor: None,
            options,
        }
    }

    pub(super) fn next<S, ShouldStop>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        edits: &mut Vec<ScalarEdit<S>>,
        should_stop: &mut ShouldStop,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
        ShouldStop: FnMut() -> bool,
    {
        loop {
            if should_stop() {
                return None;
            }
            if let Some(cursor) = &mut self.repair_cursor {
                if let Some(mov) = cursor.next(group, solution, state, edits, should_stop) {
                    return Some(mov);
                }
                if should_stop() {
                    return None;
                }
                self.repair_cursor = None;
            }

            let conflict = self.conflicts.get(self.conflict_pos)?;
            if self.occupant_pos >= conflict.occupants.len() {
                self.conflict_pos += 1;
                self.occupant_pos = 0;
                continue;
            }

            let entity_index = conflict.occupants[self.occupant_pos];
            self.occupant_pos += 1;
            if !self.seen_entities.insert(entity_index) {
                continue;
            }

            if !state.is_required(entity_index) {
                let edits = [(entity_index, None)];
                if !state.assignment_feasible_after_edits(group, solution, &edits) {
                    continue;
                }
                let scalar_edits = [group.edit(entity_index, None)];
                if let Some(mov) = move_from_edits(
                    group,
                    solution,
                    &scalar_edits,
                    "scalar_assignment_capacity_repair",
                ) {
                    return Some(mov);
                }
                continue;
            }

            self.repair_cursor = Some(EntityValueCursor {
                entities: vec![entity_index],
                entity_pos: 0,
                values: Vec::new(),
                value_pos: 0,
                value_degrees: FastMap::default(),
                options: self.options,
                kind: AssignmentMoveKind::CapacityRepair,
                augmenting: false,
            });
        }
    }
}

#[derive(Clone, Copy)]
enum OptionalAdjustmentKind {
    Release,
    Transfer,
}

pub(super) struct OptionalAdjustmentCursor {
    kind: OptionalAdjustmentKind,
    targets: Vec<usize>,
    sources: Vec<usize>,
    target_pos: usize,
    source_pos: usize,
}

impl OptionalAdjustmentCursor {
    pub(super) fn release<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
    ) -> Self {
        let mut targets = ordered_entities(group, solution, |entity_index| {
            !state.is_required(entity_index) && state.current_value(entity_index).is_some()
        });
        state.sort_entities_by_current_value_pressure(group, solution, &mut targets);
        order_candidates(&mut targets, options);
        Self {
            kind: OptionalAdjustmentKind::Release,
            targets,
            sources: Vec::new(),
            target_pos: 0,
            source_pos: 0,
        }
    }

    pub(super) fn transfer<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
    ) -> Self {
        let mut targets = ordered_entities(group, solution, |entity_index| {
            !state.is_required(entity_index) && state.current_value(entity_index).is_none()
        });
        let mut sources = ordered_entities(group, solution, |entity_index| {
            !state.is_required(entity_index) && state.current_value(entity_index).is_some()
        });
        state.sort_entities_by_current_value_pressure(group, solution, &mut sources);
        order_candidates(&mut targets, options);
        order_candidates(&mut sources, options);
        Self {
            kind: OptionalAdjustmentKind::Transfer,
            targets,
            sources,
            target_pos: 0,
            source_pos: 0,
        }
    }

    pub(super) fn next<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        match self.kind {
            OptionalAdjustmentKind::Release => self.next_release(group, solution, state),
            OptionalAdjustmentKind::Transfer => self.next_transfer(group, solution, state),
        }
    }

    fn next_release<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        while self.target_pos < self.targets.len() {
            let entity_index = self.targets[self.target_pos];
            self.target_pos += 1;
            let edits = [(entity_index, None)];
            if !state.assignment_feasible_after_edits(group, solution, &edits) {
                continue;
            }
            let scalar_edits = [group.edit(entity_index, None)];
            if let Some(mov) = move_from_edits(
                group,
                solution,
                &scalar_edits,
                "scalar_assignment_optional_release",
            ) {
                return Some(mov);
            }
        }
        None
    }

    fn next_transfer<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        while self.target_pos < self.targets.len() {
            let target = self.targets[self.target_pos];
            while self.source_pos < self.sources.len() {
                let source = self.sources[self.source_pos];
                self.source_pos += 1;
                let Some(value) = state.current_value(source) else {
                    continue;
                };
                let edits = [(source, None), (target, Some(value))];
                if !state.assignment_feasible_after_edits(group, solution, &edits) {
                    continue;
                }
                let scalar_edits = [group.edit(source, None), group.edit(target, Some(value))];
                if let Some(mov) = move_from_edits(
                    group,
                    solution,
                    &scalar_edits,
                    "scalar_assignment_optional_transfer",
                ) {
                    return Some(mov);
                }
            }
            self.target_pos += 1;
            self.source_pos = 0;
        }
        None
    }
}

pub(super) fn assigned_entities_by_position<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
) -> Vec<usize> {
    let mut entities = (0..group.entity_count(solution))
        .filter(|entity_index| state.current_value(*entity_index).is_some())
        .collect::<Vec<_>>();
    entities.sort_by_key(|entity_index| {
        (
            group.position_key(solution, *entity_index),
            group.entity_order_key(solution, *entity_index),
            *entity_index,
        )
    });
    entities
}
