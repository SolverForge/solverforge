use super::assignment_stream::Discovery;
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::{
    check_chunk, order_candidates, ordered_entities, AssignmentMoveIntent,
    ScalarAssignmentMoveOptions,
};
use super::assignment_family::AssignmentPass;
use super::assignment_path::{assignment_move_for_entity_value, AssignmentRequest};
use super::assignment_scarcity::required_value_degrees;
use super::assignment_state::ScalarAssignmentState;
use super::move_build::move_from_coordinates;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};
use solverforge_core::fast_hash::FastMap;

pub(super) type RankScratch = Option<Box<std::collections::BinaryHeap<(usize, usize, usize)>>>;

pub(super) struct EntityValueCursor {
    pub(super) entities: Vec<usize>,
    pub(super) entity_pos: usize,
    pub(super) values: Vec<usize>,
    pub(super) value_pos: usize,
    pub(super) value_degrees: FastMap<usize, usize>,
    pub(super) options: ScalarAssignmentMoveOptions,
    pub(super) kind: AssignmentMoveKind,
    // The direct pass uses opening degrees; rematches count only unassigned demand.
    pub(super) pass: AssignmentPass,
}

impl EntityValueCursor {
    pub(super) fn next<'a, S: PlanningSolution>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        edits: &mut Vec<CompoundScalarEdit<'a, S>>,
        should_stop: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>> {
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
        if self.pass == AssignmentPass::Augmenting
            && self.options.required_scarcity_ordering
            && self.value_degrees.is_empty()
            && self.entity_pos < self.entities.len()
        {
            // Preserve the traversal boundary, including failed rows before
            // it that still contribute demand. Cancellation leaves the map
            // empty so the next controlled pull retries the whole recount.
            super::assignment_scarcity::retain_unassigned(
                &mut self.entities,
                &mut self.entity_pos,
                state,
                should_stop,
            )?;
            let limit = self.options.value_candidate_limit;
            self.value_degrees =
                required_value_degrees(group, solution, &self.entities, limit, should_stop)?;
        }
        let intent = self.kind.intent();
        loop {
            if self.entity_pos == self.entities.len() {
                if !self.begin_augmenting_pass(group, solution, state, should_stop)? {
                    return None;
                }
                continue;
            }
            if should_stop.poll() {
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
                should_stop.probe();
                group.candidate_values_observed(
                    solution,
                    entity_index,
                    self.options.value_candidate_limit,
                    &mut self.values,
                    || should_stop.poll(),
                )?;
                // Both stable rankings preserve the binding's (priority, value) tie order.
                if self.kind == AssignmentMoveKind::Required
                    && self.options.required_scarcity_ordering
                {
                    let Some(()) = self.rank_scarcity(&mut state.scarcity, should_stop) else {
                        self.values.clear();
                        return None;
                    };
                } else {
                    state.sort_values_by_target_pressure(
                        &self.value_degrees,
                        group,
                        solution,
                        entity_index,
                        &mut self.values,
                        &mut || should_stop.poll(),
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
                if should_stop.poll() {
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

    fn rank_scarcity(&mut self, heap: &mut RankScratch, stop: &mut impl Discovery) -> Option<()> {
        let degree = |v: &usize| self.value_degrees.get(v).copied().unwrap_or(usize::MAX);
        if self.values.len() <= crate::phase::control::GENERATION_POLL_INTERVAL {
            self.values.sort_by_key(degree);
            return Some(());
        }
        // An interrupted build or drain can leave keys from the previous attempt.
        let heap = heap.get_or_insert_default();
        heap.clear();
        heap.reserve(self.values.len());
        for (i, &value) in self.values.iter().enumerate() {
            check_chunk(i, stop)?;
            heap.push((degree(&value), i, value));
        }
        for (i, slot) in self.values.iter_mut().rev().enumerate() {
            check_chunk(i, stop)?;
            *slot = heap.pop().expect("one key per candidate").2;
        }
        Some(())
    }

    // Restart at the first unassigned row with rematches allowed.
    fn begin_augmenting_pass<S: PlanningSolution>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        should_stop: &mut impl Discovery,
    ) -> Option<bool> {
        if self.kind != AssignmentMoveKind::Required
            || self.pass == AssignmentPass::Augmenting
            || self.options.max_depth == 0
        {
            return Some(false);
        }
        super::assignment_scarcity::retain_unassigned(
            &mut self.entities,
            &mut self.entity_pos,
            state,
            should_stop,
        )?;
        if self.entities.is_empty() {
            return Some(false);
        }
        if self.options.required_scarcity_ordering {
            let limit = self.options.value_candidate_limit;
            self.value_degrees =
                required_value_degrees(group, solution, &self.entities, limit, should_stop)?;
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

    // A placement invalidates even the next row's pre-commit values.
    pub(super) fn resume_after_placement(&mut self, placed: usize) {
        if self.entities.get(self.entity_pos) == Some(&placed) {
            self.entity_pos += 1;
        }
        self.values.clear();
        self.value_pos = 0;
    }

    // A committed rematch may change even untouched domains. Never subtract
    // a retired row's post-commit candidates from its pre-commit counts.
    pub(super) fn invalidate_augmenting_degrees(&mut self) {
        if self.pass == AssignmentPass::Augmenting {
            self.value_degrees = FastMap::default();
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
    conflict_pos: usize,
    occupant_pos: usize,
    repair_cursor: Option<EntityValueCursor>,
    options: ScalarAssignmentMoveOptions,
}

impl CapacityCursor {
    pub(super) fn new<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        state.prepare_capacity_conflicts(group, solution, stop)?;
        Some(Self {
            conflict_pos: 0,
            occupant_pos: 0,
            repair_cursor: None,
            options,
        })
    }

    pub(super) fn next<'a, S, ShouldStop>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        edits: &mut Vec<CompoundScalarEdit<'a, S>>,
        should_stop: &mut ShouldStop,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
        ShouldStop: Discovery,
    {
        loop {
            if should_stop.poll() {
                return None;
            }
            if let Some(cursor) = &mut self.repair_cursor {
                if let Some(mov) = cursor.next(group, solution, state, edits, should_stop) {
                    return Some(mov);
                }
                if should_stop.poll() {
                    return None;
                }
                self.repair_cursor = None;
            }

            let occupants = state.capacity_conflict(self.conflict_pos)?;
            if self.occupant_pos >= occupants.len() {
                self.conflict_pos += 1;
                self.occupant_pos = 0;
                continue;
            }

            let entity_index = occupants[self.occupant_pos];
            self.occupant_pos += 1;

            if !state.is_required(entity_index) {
                let edits = [(entity_index, None)];
                if let Some(mov) = move_from_coordinates(
                    group,
                    solution,
                    state,
                    &edits,
                    "scalar_assignment_capacity_repair",
                    &mut should_stop.probes(),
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
    pub(super) fn into_pressure_rows(self) -> Vec<usize> {
        match self.kind {
            OptionalAdjustmentKind::Release => self.targets,
            OptionalAdjustmentKind::Transfer => self.sources,
        }
    }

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

    pub(super) fn next<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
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

    fn next_release<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.target_pos < self.targets.len() {
            if stop_scan.poll() {
                return None;
            }
            let entity_index = self.targets[self.target_pos];
            self.target_pos += 1;
            let edits = [(entity_index, None)];
            if let Some(mov) = move_from_coordinates(
                group,
                solution,
                state,
                &edits,
                "scalar_assignment_optional_release",
                &mut stop_scan.probes(),
            ) {
                return Some(mov);
            }
        }
        None
    }

    fn next_transfer<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.target_pos < self.targets.len() {
            if stop_scan.poll() {
                return None;
            }
            let target = self.targets[self.target_pos];
            while self.source_pos < self.sources.len() {
                if stop_scan.poll() {
                    return None;
                }
                let source = self.sources[self.source_pos];
                self.source_pos += 1;
                let Some(value) = state.current_value(source) else {
                    continue;
                };
                let edits = [(source, None), (target, Some(value))];
                if let Some(mov) = move_from_coordinates(
                    group,
                    solution,
                    state,
                    &edits,
                    "scalar_assignment_optional_transfer",
                    &mut stop_scan.probes(),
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

#[cfg(test)]
mod tests;
