use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::{
    normalized_move_key, AssignmentMoveKey, ScalarAssignmentMoveOptions,
};
use super::assignment_cycle::CycleWindowCursor;
use super::assignment_entity::{AssignmentMoveKind, CapacityCursor, OptionalAdjustmentCursor};
use super::assignment_family::{AssignmentFamilyCursor, AssignmentMoveFamily};
use super::assignment_pair::PairWindowCursor;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_index::{assigned_value_sequence_index, AssignedValueSequenceIndex};
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use crate::phase::construction::ConstructionSlotId;
use crate::planning::ScalarEdit;
use solverforge_core::fast_hash::FastSet;

/* Buffers `resume_after_placement` refills on every placement: the rows
whose value changed and the candidate values of a retired row. */
#[derive(Default)]
pub(super) struct ResumeScratch {
    changed: Vec<(usize, Option<usize>)>,
    values: Vec<usize>,
}

pub(crate) struct ScalarAssignmentMoveCursor<S>
where
    S: PlanningSolution,
{
    marker: std::marker::PhantomData<fn() -> S>,
    options: ScalarAssignmentMoveOptions,
    state: ScalarAssignmentState,
    // Built lazily on the first value-driven family open of a step; every
    // candidate build rolls the state back, so the index content is
    // identical for every open within one step.
    index_cache: Option<AssignedValueSequenceIndex>,
    family_slots: Vec<AssignmentFamilySlot>,
    family_pos: usize,
    seen: FastSet<AssignmentMoveKey>,
    yielded: usize,
    // The edit list every augmenting-path discovery of this cursor refills.
    edit_scratch: Vec<ScalarEdit<S>>,
}

mod dispatch;
use dispatch::next_family_move;

#[cfg(test)]
#[path = "tests/index_laziness.rs"]
mod index_laziness;

struct AssignmentFamilySlot {
    family: AssignmentMoveFamily,
    cursor: AssignmentFamilyCursor,
    exhausted: bool,
}

impl<S> ScalarAssignmentMoveCursor<S>
where
    S: PlanningSolution,
{
    #[cfg(test)]
    pub(crate) fn new(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        options: ScalarAssignmentMoveOptions,
    ) -> Self {
        Self::with_pooled_state(options, ScalarAssignmentState::new(group, solution))
    }

    /// Use the retained base directly; membership has already been validated.
    pub(crate) fn with_pooled_state(
        options: ScalarAssignmentMoveOptions,
        state: ScalarAssignmentState,
    ) -> Self {
        Self::from_family_range_with_state(
            options,
            AssignmentMoveFamily::Required,
            AssignmentMoveFamily::EjectionReinsert,
            true,
            state,
        )
    }

    /// Moves the maintained assignment base out of the step cursor so the
    /// solve-owned slot can retain it for the next step.
    pub(crate) fn into_state(self) -> ScalarAssignmentState {
        self.state
    }

    pub(super) fn exclude_completed_optional_entities(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        completed: &FastSet<ConstructionSlotId>,
    ) {
        if self.family_slots.len() != 1
            || self.family_slots[0].family != AssignmentMoveFamily::OptionalAssign
        {
            return;
        }
        // Keep occupancy intact: completed rows can still block an assignment.
        // Exclude roots before generation so they cannot consume the move budget.
        let binding_index = group.target().construction_binding_index();
        self.family_slots[0].cursor = AssignmentFamilyCursor::optional_entity_values(
            group,
            solution,
            &self.state,
            self.options,
            |entity| completed.contains(&ConstructionSlotId::new(binding_index, entity)),
        );
    }
    /* `retained` is the required-flag buffer of the construction's previous
    generator; a row that read as required there stays required here. */
    pub(crate) fn required(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        options: ScalarAssignmentMoveOptions,
        retained: Vec<bool>,
    ) -> Self {
        Self::from_family_range_with_state(
            options,
            AssignmentMoveFamily::Required,
            AssignmentMoveFamily::Required,
            false,
            ScalarAssignmentState::retaining_required(group, solution, retained),
        )
    }

    pub(crate) fn optional_construction(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        options: ScalarAssignmentMoveOptions,
        retained: Vec<bool>,
    ) -> Self {
        Self::from_family_range_with_state(
            options,
            AssignmentMoveFamily::OptionalAssign,
            AssignmentMoveFamily::OptionalAssign,
            false,
            ScalarAssignmentState::retaining_required(group, solution, retained),
        )
    }

    /* Hands the required-flag buffer to the construction's next fresh
    generator when this one is done. */
    pub(super) fn take_required_rows(&mut self) -> Vec<bool> {
        self.state.take_required()
    }

    fn from_family_range_with_state(
        options: ScalarAssignmentMoveOptions,
        family: AssignmentMoveFamily,
        stop_after: AssignmentMoveFamily,
        spread_budget: bool,
        state: ScalarAssignmentState,
    ) -> Self {
        let families = if spread_budget {
            AssignmentMoveFamily::range(family, stop_after)
        } else {
            vec![family]
        };
        Self {
            state,
            marker: std::marker::PhantomData,
            options,
            family_slots: families
                .into_iter()
                .map(|family| AssignmentFamilySlot {
                    family,
                    cursor: AssignmentFamilyCursor::Empty,
                    exhausted: false,
                })
                .collect(),
            family_pos: 0,
            index_cache: None,
            seen: FastSet::default(),
            yielded: 0,
            edit_scratch: Vec::new(),
        }
    }

    // Touched rows cover writes, not dependencies of solution-wide hooks.
    // Reopen required discovery when a previously optional row becomes required.
    pub(super) fn resume_after_placement(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        touched: &[usize],
        placed: usize,
        scratch: &mut ResumeScratch,
    ) -> bool {
        let ResumeScratch { changed, values } = scratch;
        changed.clear();
        changed.extend(
            touched
                .iter()
                .map(|entity| (*entity, group.current_value(solution, *entity)))
                .filter(|(entity, value)| self.state.current_value(*entity) != *value),
        );
        for (entity, value) in changed.iter() {
            if value.is_some()
                && self.state.current_value(*entity).is_none()
                && self.state.is_required(*entity)
            {
                for slot in &mut self.family_slots {
                    if let AssignmentFamilyCursor::EntityValues(cursor) = &mut slot.cursor {
                        cursor.retire_required_row(group, solution, *entity, values);
                    }
                }
            }
        }
        let any_changed = !changed.is_empty();
        let new_obligation = if any_changed && group.has_membership_hooks() {
            let rows = (0..self.state.row_count()).map(|i| (i, group.current_value(solution, i)));
            self.state.refresh_rows(group, solution, rows, true)
        } else {
            self.state
                .refresh_rows(group, solution, changed.iter().copied(), true)
        };
        for slot in &mut self.family_slots {
            if new_obligation && slot.family == AssignmentMoveFamily::Required {
                slot.cursor = AssignmentFamilyCursor::Empty;
                slot.exhausted = false;
            } else {
                slot.cursor.resume_after_placement(placed);
            }
        }
        self.index_cache = None;
        self.seen.clear();
        self.yielded = 0;
        any_changed
    }

    pub(crate) fn next_move_with_control<ShouldStop>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        should_stop: &mut ShouldStop,
    ) -> Option<CompoundScalarMove<S>>
    where
        ShouldStop: FnMut() -> bool,
    {
        if should_stop() {
            return None;
        }
        self.pull_family(group, solution, should_stop, &mut ())
    }

    pub(crate) fn pull_family(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CompoundScalarMove<S>> {
        if self.options.max_moves == 0 || self.yielded >= self.options.max_moves {
            return None;
        }

        let mut exhausted_turns = 0;
        while exhausted_turns < self.family_slots.len() {
            if should_stop() {
                return None;
            }
            let slot_index = if let Some(w) = work.ledger().filter(|w| w.learn_family) {
                let ordinal = w.choose_family(self.options.entity_offset)?;
                self.family_slots
                    .iter()
                    .position(|slot| slot.family as usize == ordinal)?
            } else {
                let i = self.family_pos % self.family_slots.len();
                self.family_pos = (i + 1) % self.family_slots.len();
                i
            };
            if self.family_slots[slot_index].exhausted {
                exhausted_turns += 1;
                continue;
            }
            let family = self.family_slots[slot_index].family as usize;
            let start = work.ledger().map(|w| w.meter);
            let Some(candidate) =
                self.next_slot_move(group, solution, slot_index, should_stop, work)
            else {
                if let Some(w) = work.ledger() {
                    w.family(family, false, false, start.unwrap());
                }
                if should_stop() {
                    return None;
                }
                exhausted_turns += 1;
                continue;
            };
            exhausted_turns = 0;
            let unique = self.seen.insert(normalized_move_key(&candidate));
            if let Some(w) = work.ledger() {
                w.family(family, unique, !unique, start.unwrap());
            }
            if !unique {
                continue;
            }
            self.yielded += 1;
            return Some(candidate);
        }
        None
    }

    fn next_slot_move<ShouldStop>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        slot_index: usize,
        should_stop: &mut ShouldStop,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CompoundScalarMove<S>>
    where
        ShouldStop: FnMut() -> bool,
    {
        if matches!(
            self.family_slots[slot_index].cursor,
            AssignmentFamilyCursor::Empty
        ) {
            let family = self.family_slots[slot_index].family;
            if let Some(w) = work.ledger() {
                w.meter.opens += 1;
            }
            let cursor =
                self.open_family_cursor(group, solution, family, self.options, should_stop, work)?;
            self.family_slots[slot_index].cursor = cursor;
            if matches!(
                self.family_slots[slot_index].cursor,
                AssignmentFamilyCursor::Empty
            ) {
                self.family_slots[slot_index].exhausted = true;
                return None;
            }
        }

        let candidate = {
            let cursor = &mut self.family_slots[slot_index].cursor;
            let index = self.index_cache.as_ref();
            next_family_move(
                cursor,
                index,
                group,
                solution,
                &mut self.state,
                &mut self.edit_scratch,
                should_stop,
            )
        };
        if candidate.is_none() && !should_stop() {
            self.family_slots[slot_index].exhausted = true;
        }
        candidate
    }

    /// Builds the assigned value/sequence index once per step. Family opens
    /// and pulls borrow it; no family cursor owns a copy any more. Builds
    /// are pure reads of the committed solution/state (every candidate
    /// build rolls back), so the content is identical across opens within
    /// a step.
    fn build_index_if_needed(&mut self, work: &mut impl crate::stats::choice::Observe) {
        if self.index_cache.is_none() {
            if let Some(w) = work.ledger() {
                w.meter.index_rows += self.state.sequence_entries().len() as u128;
            }
            self.index_cache = Some(assigned_value_sequence_index(&self.state, self.options));
        }
    }

    fn open_family_cursor<ShouldStop>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        family: AssignmentMoveFamily,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut ShouldStop,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<AssignmentFamilyCursor>
    where
        ShouldStop: FnMut() -> bool,
    {
        if matches!(family, AssignmentMoveFamily::Required) {
            return AssignmentFamilyCursor::required_entity_values(
                group,
                solution,
                &self.state,
                options,
                should_stop,
            );
        }
        let cursor = match family {
            AssignmentMoveFamily::Required => unreachable!("required cursor opened above"),
            AssignmentMoveFamily::OptionalAssign => AssignmentFamilyCursor::optional_entity_values(
                group,
                solution,
                &self.state,
                options,
                |_| false,
            ),
            AssignmentMoveFamily::SequenceWindow => AssignmentFamilyCursor::PairWindow(
                PairWindowCursor::sequence_window(group, solution, options),
            ),
            AssignmentMoveFamily::Rematch => AssignmentFamilyCursor::PairWindow(
                PairWindowCursor::rematch(group, solution, &self.state, options),
            ),
            AssignmentMoveFamily::AugmentingRematch => AssignmentFamilyCursor::CycleWindow(
                CycleWindowCursor::augmenting(group, solution, &self.state, options),
            ),
            AssignmentMoveFamily::Swap => AssignmentFamilyCursor::PairWindow(
                PairWindowCursor::swap(group, solution, &self.state, options),
            ),
            AssignmentMoveFamily::PairedReassignment => AssignmentFamilyCursor::PairWindow(
                PairWindowCursor::paired(group, solution, &self.state, options),
            ),
            AssignmentMoveFamily::ValueWindowSwap => {
                self.build_index_if_needed(work);
                AssignmentFamilyCursor::ValueWindow(
                    super::assignment_block::ValueWindowCursor::new(
                        options,
                        self.index_cache.as_ref().expect("just built"),
                    ),
                )
            }
            AssignmentMoveFamily::ValueLongWindowSwap => {
                self.build_index_if_needed(work);
                AssignmentFamilyCursor::ValueLongWindow(
                    super::assignment_block::ValueLongWindowCursor::new(
                        options,
                        self.index_cache.as_ref().expect("just built"),
                    ),
                )
            }
            AssignmentMoveFamily::ValueRunGapSwap => {
                self.build_index_if_needed(work);
                AssignmentFamilyCursor::ValueRunGapSwap(
                    super::assignment_value_run::ValueRunGapSwapCursor::new(
                        options,
                        self.index_cache.as_ref().expect("just built"),
                    ),
                )
            }
            AssignmentMoveFamily::ValueRunRelease => {
                self.build_index_if_needed(work);
                AssignmentFamilyCursor::ValueRunRelease(
                    super::assignment_value_release::ValueRunReleaseCursor::new(
                        options,
                        self.index_cache.as_ref().expect("just built"),
                    ),
                )
            }
            AssignmentMoveFamily::ValueWindowCycle => {
                self.build_index_if_needed(work);
                AssignmentFamilyCursor::ValueWindowCycle(
                    super::assignment_value_cycle::ValueWindowCycleCursor::new(
                        options,
                        self.index_cache.as_ref().expect("just built"),
                    ),
                )
            }
            AssignmentMoveFamily::ValueBlockReassignment => {
                self.build_index_if_needed(work);
                AssignmentFamilyCursor::ValueBlockReassignment(
                    super::assignment_block::ValueBlockReassignmentCursor::new(
                        options,
                        self.index_cache.as_ref().expect("just built"),
                    ),
                )
            }
            AssignmentMoveFamily::Reassignment => AssignmentFamilyCursor::entity_values(
                self.state
                    .assigned_by_pressure(group, solution, false, work),
                options,
                AssignmentMoveKind::Reassignment,
                work.ledger()
                    .filter(|_| self.state.guide_penalties)
                    .and_then(|w| w.penalties.active(group.target.descriptor_index)),
            ),
            AssignmentMoveFamily::OptionalTransfer => AssignmentFamilyCursor::OptionalAdjustment(
                OptionalAdjustmentCursor::transfer(group, solution, &mut self.state, options, work),
            ),
            AssignmentMoveFamily::OptionalRelease => AssignmentFamilyCursor::OptionalAdjustment(
                OptionalAdjustmentCursor::release(group, solution, &mut self.state, options, work),
            ),
            AssignmentMoveFamily::EjectionReinsert => AssignmentFamilyCursor::CycleWindow(
                CycleWindowCursor::ejection(group, solution, &self.state, options),
            ),
            AssignmentMoveFamily::Capacity => AssignmentFamilyCursor::Capacity(
                CapacityCursor::new(group, solution, &self.state, options),
            ),
            AssignmentMoveFamily::Done => AssignmentFamilyCursor::Empty,
        };
        if should_stop() {
            None
        } else {
            Some(cursor)
        }
    }
}
