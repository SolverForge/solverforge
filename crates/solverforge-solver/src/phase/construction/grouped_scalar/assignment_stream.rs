use solverforge_core::domain::PlanningSolution;

#[cfg(test)]
use super::assignment_candidate::{normalized_move_key, AssignmentMoveKey};
use super::assignment_candidate::{AssignmentMoveIndex, PrefixScan, ScalarAssignmentMoveOptions};
use super::assignment_cycle::CycleWindowCursor;
use super::assignment_entity::{CapacityCursor, OptionalAdjustmentCursor};
use super::assignment_family::{AssignmentFamilyCursor, AssignmentMoveFamily};
use super::assignment_pair::PairWindowCursor;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_index::AssignedValueSequenceIndex;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use crate::phase::construction::ConstructionSlotId;
use solverforge_core::fast_hash::FastSet;

#[derive(Default)]
pub(super) struct ResumeScratch {
    changed: Vec<(usize, Option<usize>)>,
}

pub(crate) struct ScalarAssignmentMoveCursor<'a, S, const PLACEMENT: bool = false>
where
    S: PlanningSolution,
{
    pending: Option<Box<(CompoundScalarMove<'a, S>, PrefixScan)>>,
    options: ScalarAssignmentMoveOptions,
    state: ScalarAssignmentState,
    // All value families borrow the same rotated coordinates.
    index_cache: Option<AssignedValueSequenceIndex>,
    family_slots: Vec<AssignmentFamilySlot>,
    family_pos: usize,
    retry_slot: Option<usize>,
    seen: AssignmentMoveIndex,
    yielded: usize,
    interval_prefixes: bool,
}

mod dispatch;
#[cfg(test)]
use dispatch::next_family_move;
pub(super) use dispatch::{Discovery, Probes, Scan};

#[cfg(test)]
#[path = "tests/augmenting_degrees.rs"]
mod augmenting_degrees;
#[cfg(test)]
#[path = "tests/index_laziness.rs"]
mod index_laziness;

struct AssignmentFamilySlot {
    family: AssignmentMoveFamily,
    cursor: AssignmentFamilyCursor,
    exhausted: bool,
}

impl<S: PlanningSolution> ScalarAssignmentMoveCursor<'_, S> {
    #[cfg(test)]
    pub(crate) fn new(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        options: ScalarAssignmentMoveOptions,
    ) -> Self {
        Self::with_pooled_state(options, ScalarAssignmentState::new(group, solution))
    }

    pub(crate) fn with_interval_prefixes(mut self, enabled: bool) -> Self {
        self.interval_prefixes = enabled;
        self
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
}

// Construction opens a single entity domain. Keep window and repair-family
// dispatch out of the generated placement loop for each control callback.
impl<S: PlanningSolution> ScalarAssignmentMoveCursor<'_, S, true> {
    pub(super) fn exclude_completed_optional_entities(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        completed: &FastSet<ConstructionSlotId>,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        if self.family_slots.len() != 1
            || self.family_slots[0].family != AssignmentMoveFamily::OptionalAssign
        {
            return Some(());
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
            stop,
        )?;
        Some(())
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
}

impl<'a, S: PlanningSolution, const PLACEMENT: bool> ScalarAssignmentMoveCursor<'a, S, PLACEMENT> {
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
            pending: None,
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
            retry_slot: None,
            index_cache: None,
            seen: AssignmentMoveIndex::default(),
            yielded: 0,
            interval_prefixes: false,
        }
    }

    // Touched rows cover writes, not dependencies of solution-wide hooks.
    // A commit can also change support on any unplaced row.
    pub(super) fn resume_after_placement(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        touched: &[usize],
        placed: usize,
        scratch: &mut ResumeScratch,
    ) -> bool {
        let changed = &mut scratch.changed;
        changed.clear();
        changed.extend(
            touched
                .iter()
                .map(|entity| (*entity, group.current_value(solution, *entity)))
                .filter(|(entity, value)| self.state.current_value(*entity) != *value),
        );
        let any_changed = !changed.is_empty();
        self.state.finish_step(self.index_cache.take());
        let new_obligation = if any_changed && group.has_membership_hooks() {
            self.state.refresh_placement(group, solution, changed)
        } else {
            self.state
                .refresh_rows(group, solution, changed.iter().copied(), true)
        };
        let rerank = any_changed && self.options.rank_support;
        for slot in &mut self.family_slots {
            if (new_obligation || rerank) && slot.family == AssignmentMoveFamily::Required {
                slot.cursor.invalidate_required(new_obligation);
                slot.exhausted = false;
            } else {
                if any_changed {
                    if let AssignmentFamilyCursor::EntityValues(cursor) = &mut slot.cursor {
                        cursor.invalidate_augmenting_degrees();
                    }
                }
                slot.cursor.resume_after_placement(placed);
            }
        }
        self.pending = None;
        self.retry_slot = None;
        self.seen.clear();
        self.yielded = 0;
        any_changed
    }

    pub(crate) fn next_move_with_control(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        should_stop: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<'a, S>> {
        if should_stop() {
            return None;
        }
        self.pull_family(group, solution, should_stop, &mut ())
    }

    pub(crate) fn pull_family(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CompoundScalarMove<'a, S>> {
        if self.options.max_moves == 0 || self.yielded >= self.options.max_moves {
            return None;
        }

        let mut exhausted_turns = 0;
        while exhausted_turns < self.family_slots.len() {
            if should_stop() {
                return None;
            }
            let slot_index = if let Some(slot) = self.retry_slot.take() {
                slot
            } else if let Some(w) = work.ledger().filter(|w| w.learn_family) {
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
            // Dispatch rechecks control to distinguish exhaustion from interruption.
            // Keep a single stop signal and the reserved turn until retry.
            let mut stopped = false;
            let mut stop = || {
                stopped = stopped || should_stop();
                stopped
            };
            let (candidate, mut scan) = if let Some(pending) = self.pending.take() {
                let (candidate, scan) = *pending;
                (Some(candidate), scan)
            } else {
                (
                    self.next_slot_move(group, solution, slot_index, &mut stop, work),
                    self.seen.begin(),
                )
            };
            let Some(mut candidate) = candidate else {
                if stopped || work.stopped() {
                    self.retry_slot = Some(slot_index);
                    return None;
                }
                if let Some(w) = work.ledger() {
                    w.family(family, false, false, start.unwrap());
                }
                exhausted_turns += 1;
                continue;
            };
            exhausted_turns = 0;
            let interval = candidate.prefix_ends().is_some();
            let unique = if work.stopped() {
                None
            } else {
                self.seen
                    .scan(&mut candidate, &mut scan, || stop() || work.stopped())
            };
            let Some(unique) = unique else {
                // Discovery already advanced. Resume this turn without regenerating the move.
                self.pending = Some(Box::new((candidate, scan)));
                self.retry_slot = Some(slot_index);
                return None;
            };
            if let Some(w) = work.ledger() {
                w.family(family, unique, !unique, start.unwrap());
                if interval && unique {
                    w.mark_interval(family);
                }
            }
            if !unique {
                continue;
            }
            self.yielded += 1;
            return Some(candidate);
        }
        None
    }

    fn open_family_cursor(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        family: AssignmentMoveFamily,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<AssignmentFamilyCursor> {
        let mut stop_open = || should_stop() || work.stopped();
        let cursor = match family {
            AssignmentMoveFamily::Required => {
                return AssignmentFamilyCursor::required_entity_values(
                    group,
                    solution,
                    &mut self.state,
                    options,
                    &mut dispatch::Observed(should_stop, work),
                );
            }
            AssignmentMoveFamily::OptionalAssign => AssignmentFamilyCursor::optional_entity_values(
                group,
                solution,
                &self.state,
                options,
                |_| false,
                &mut stop_open,
            )?,
            _ if PLACEMENT => unreachable!("placement requires an entity domain"),
            AssignmentMoveFamily::SequenceWindow => {
                AssignmentFamilyCursor::PairWindow(PairWindowCursor::sequence_window(
                    group,
                    solution,
                    &self.state,
                    options,
                    &mut stop_open,
                )?)
            }
            AssignmentMoveFamily::Rematch => {
                AssignmentFamilyCursor::PairWindow(PairWindowCursor::rematch(
                    group,
                    solution,
                    &mut self.state,
                    options,
                    &mut stop_open,
                )?)
            }
            AssignmentMoveFamily::AugmentingRematch => {
                AssignmentFamilyCursor::CycleWindow(CycleWindowCursor::augmenting(
                    group,
                    solution,
                    &mut self.state,
                    options,
                    &mut stop_open,
                )?)
            }
            AssignmentMoveFamily::Swap => AssignmentFamilyCursor::PairWindow(
                PairWindowCursor::swap(group, solution, &mut self.state, options, &mut stop_open)?,
            ),
            AssignmentMoveFamily::PairedReassignment => {
                AssignmentFamilyCursor::PairWindow(PairWindowCursor::paired(
                    group,
                    solution,
                    &mut self.state,
                    options,
                    &mut stop_open,
                )?)
            }
            AssignmentMoveFamily::ValueWindowSwap => AssignmentFamilyCursor::ValueWindow(
                super::assignment_block::ValueWindowCursor::new(
                    options,
                    self.value_index(should_stop, work)?,
                ),
            ),
            // Dynamic edits retain a host slot handle per row. Keep those on
            // the ordinary window path rather than cloning handles for trials.
            AssignmentMoveFamily::ValueLongWindowSwap
                if self.interval_prefixes && !group.target().is_dynamic() =>
            {
                let rank = work.ledger().map_or(0, |w| w.interval_rank());
                AssignmentFamilyCursor::Interval(
                    super::assignment_value_interval::IntervalCursor::new(
                        options,
                        self.value_index(should_stop, work)?,
                        rank,
                    ),
                )
            }
            AssignmentMoveFamily::ValueLongWindowSwap => AssignmentFamilyCursor::ValueLongWindow(
                super::assignment_block::ValueLongWindowCursor::new(
                    options,
                    self.value_index(should_stop, work)?,
                ),
            ),
            AssignmentMoveFamily::ValueRunGapSwap => AssignmentFamilyCursor::ValueRunGapSwap(
                super::assignment_value_run::ValueRunGapSwapCursor::new(
                    options,
                    self.value_index(should_stop, work)?,
                ),
            ),
            AssignmentMoveFamily::ValueRunRelease => AssignmentFamilyCursor::ValueRunRelease(
                super::assignment_value_release::ValueRunReleaseCursor::new(
                    options,
                    self.value_index(should_stop, work)?,
                ),
            ),
            AssignmentMoveFamily::ValueWindowCycle => AssignmentFamilyCursor::ValueWindowCycle(
                super::assignment_value_cycle::ValueWindowCycleCursor::new(
                    options,
                    self.value_index(should_stop, work)?,
                ),
            ),
            AssignmentMoveFamily::ValueBlockReassignment => {
                AssignmentFamilyCursor::ValueBlockReassignment(
                    super::assignment_block::ValueBlockReassignmentCursor::new(
                        options,
                        self.value_index(should_stop, work)?,
                    ),
                )
            }
            AssignmentMoveFamily::Reassignment => AssignmentFamilyCursor::reassignment(
                group,
                solution,
                &mut self.state,
                options,
                work,
                should_stop,
            )?,
            AssignmentMoveFamily::OptionalTransfer => {
                let cursor = OptionalAdjustmentCursor::transfer(
                    group,
                    solution,
                    &mut self.state,
                    options,
                    work,
                    should_stop,
                )?;
                AssignmentFamilyCursor::OptionalAdjustment(cursor)
            }
            AssignmentMoveFamily::OptionalRelease => {
                let cursor = OptionalAdjustmentCursor::release(
                    group,
                    solution,
                    &mut self.state,
                    options,
                    work,
                    should_stop,
                )?;
                AssignmentFamilyCursor::OptionalAdjustment(cursor)
            }
            AssignmentMoveFamily::EjectionReinsert => {
                AssignmentFamilyCursor::CycleWindow(CycleWindowCursor::ejection(
                    group,
                    solution,
                    &mut self.state,
                    options,
                    &mut stop_open,
                )?)
            }
            AssignmentMoveFamily::Capacity => AssignmentFamilyCursor::Capacity(
                CapacityCursor::new(group, solution, &mut self.state, options, &mut stop_open)?,
            ),
            AssignmentMoveFamily::Done => AssignmentFamilyCursor::Empty,
        };
        if should_stop() {
            cursor.recycle(&mut self.state);
            None
        } else {
            Some(cursor)
        }
    }
}
