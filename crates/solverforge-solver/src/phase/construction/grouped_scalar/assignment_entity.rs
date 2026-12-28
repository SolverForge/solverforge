use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::{
    order_candidates, ordered_entities, AssignmentMoveIntent, ScalarAssignmentMoveOptions,
};
use super::assignment_family::AssignmentPass;
use super::assignment_path::{
    assignment_move_for_entity_value, move_from_edits, AssignmentRequest,
};
use super::assignment_scarcity::{required_value_degrees, sort_values_by_required_scarcity};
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
    // Place free values before any rematches. The direct pass uses opening
    // degrees; the augmenting pass counts only unassigned demand.
    pub(super) pass: AssignmentPass,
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
        if self.pass == AssignmentPass::RefreshSupport {
            self.entities = super::assignment_scarcity::required_entities_by_scarcity(
                group,
                solution,
                state,
                self.options,
                None,
                should_stop,
            )?;
            order_candidates(&mut self.entities, self.options);
            self.pass = AssignmentPass::Direct;
        }
        let intent = self.kind.intent();
        loop {
            if self.entity_pos == self.entities.len() {
                if !self.begin_augmenting_pass(group, solution, state, should_stop)? {
                    return None;
                }
                continue;
            }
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
                continue;
            }
            if self.values.is_empty() {
                group.candidate_values_into(
                    solution,
                    entity_index,
                    self.options.value_candidate_limit,
                    &mut self.values,
                );
                // Both stable rankings preserve the binding's (priority, value) tie order.
                if self.kind == AssignmentMoveKind::Required
                    && self.options.required_scarcity_ordering
                {
                    sort_values_by_required_scarcity(&self.value_degrees, &mut self.values);
                } else {
                    state.sort_values_by_target_pressure(
                        &self.value_degrees,
                        group,
                        solution,
                        entity_index,
                        &mut self.values,
                        should_stop,
                    )?;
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
            self.entity_pos += 1;
            self.values.clear();
            self.value_pos = 0;
        }
    }

    /* Ends the direct pass of a required cursor: generation restarts at the
    first row with rematches allowed, and the value degrees are recounted
    over the rows still unassigned. `Some(false)` when there is no
    augmenting pass to run, `None` when stopped while recounting. */
    fn begin_augmenting_pass<S, ShouldStop>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        should_stop: &mut ShouldStop,
    ) -> Option<bool>
    where
        S: PlanningSolution,
        ShouldStop: FnMut() -> bool,
    {
        if self.kind != AssignmentMoveKind::Required
            || self.pass == AssignmentPass::Augmenting
            || self.options.max_depth == 0
        {
            return Some(false);
        }
        self.entities
            .retain(|entity_index| state.current_value(*entity_index).is_none());
        // Compaction moves the end of the direct pass. A cancelled recount
        // must retry at that boundary, not at the old length.
        self.entity_pos = self.entities.len();
        if self.entities.is_empty() {
            return Some(false);
        }
        if self.options.required_scarcity_ordering {
            self.value_degrees = required_value_degrees(
                group,
                solution,
                &self.entities,
                self.options.value_candidate_limit,
                should_stop,
            )?;
        }
        self.pass = AssignmentPass::Augmenting;
        self.entity_pos = 0;
        self.values.clear();
        self.value_pos = 0;
        Some(true)
    }

    fn request_depth(&self) -> usize {
        if self.kind == AssignmentMoveKind::Required && self.pass != AssignmentPass::Augmenting {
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
    }

    /* Drops a required row the augmenting pass assigned from the value
    degrees, so they keep counting only the rows that still need a value.
    The direct pass keeps the degrees it started with. */
    pub(super) fn retire_required_row<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity_index: usize,
        values: &mut Vec<usize>,
    ) {
        // Adaptive construction reopens after each augmenting commit.
        // Its old degrees cannot be retired from a post-commit domain.
        if self.options.rank_support
            || self.pass != AssignmentPass::Augmenting
            || self.value_degrees.is_empty()
        {
            return;
        }
        values.clear();
        group.target.extend_candidate_values(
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
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        Some(Self {
            conflicts: state.capacity_conflicts(group, solution, stop)?,
            conflict_pos: 0,
            occupant_pos: 0,
            seen_entities: FastSet::default(),
            repair_cursor: None,
            options,
        })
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
                pass: AssignmentPass::Direct,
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
    pub(super) fn release<S: PlanningSolution>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        work: &mut impl crate::stats::choice::Observe,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        let mut targets = state.assigned_by_pressure(group, solution, true, work, stop)?;
        order_candidates(&mut targets, options);
        state.guide_endpoints(group, solution, &mut targets, work);
        Some(Self {
            kind: OptionalAdjustmentKind::Release,
            targets,
            sources: Vec::new(),
            target_pos: 0,
            source_pos: 0,
        })
    }

    pub(super) fn transfer<S: PlanningSolution>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        work: &mut impl crate::stats::choice::Observe,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        let mut targets = ordered_entities(
            group,
            solution,
            |entity_index| {
                !state.is_required(entity_index) && state.current_value(entity_index).is_none()
            },
            &mut || stop() || work.stopped(),
        )?;
        let mut sources = state.assigned_by_pressure(group, solution, true, work, stop)?;
        order_candidates(&mut targets, options);
        order_candidates(&mut sources, options);
        state.guide_endpoints(group, solution, &mut sources, work);
        Some(Self {
            kind: OptionalAdjustmentKind::Transfer,
            targets,
            sources,
            target_pos: 0,
            source_pos: 0,
        })
    }

    pub(super) fn next<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        match self.kind {
            OptionalAdjustmentKind::Release => self.next_release(group, solution, state, stop_scan),
            OptionalAdjustmentKind::Transfer => {
                self.next_transfer(group, solution, state, stop_scan)
            }
        }
    }

    fn next_release<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        while self.target_pos < self.targets.len() {
            if stop_scan() {
                return None;
            }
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
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        while self.target_pos < self.targets.len() {
            if stop_scan() {
                return None;
            }
            let target = self.targets[self.target_pos];
            while self.source_pos < self.sources.len() {
                if stop_scan() {
                    return None;
                }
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
