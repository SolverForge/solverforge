use super::assignment_stream::Discovery;
use solverforge_core::domain::PlanningSolution;

use super::assignment_block::{
    ValueBlockReassignmentCursor, ValueLongWindowCursor, ValueWindowCursor,
};
use super::assignment_candidate::{rotate_positions, ScalarAssignmentMoveOptions};
use super::assignment_cycle::CycleWindowCursor;
use super::assignment_entity::{
    AssignmentMoveKind, CapacityCursor, EntityValueCursor, OptionalAdjustmentCursor,
};
use super::assignment_pair::PairWindowCursor;
use super::assignment_scarcity::required_entities_by_scarcity;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_cycle::ValueWindowCycleCursor;
use super::assignment_value_release::ValueRunReleaseCursor;
use super::assignment_value_run::ValueRunGapSwapCursor;
use crate::builder::ScalarAssignmentBinding;
use solverforge_core::fast_hash::FastMap;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AssignmentPass {
    Direct,
    RefreshSupport,
    Augmenting,
}

pub(super) enum AssignmentFamilyCursor {
    EntityValues(EntityValueCursor),
    Capacity(CapacityCursor),
    OptionalAdjustment(OptionalAdjustmentCursor),
    PairWindow(PairWindowCursor),
    CycleWindow(CycleWindowCursor),
    ValueWindow(ValueWindowCursor),
    ValueLongWindow(ValueLongWindowCursor),
    Interval(super::assignment_value_interval::IntervalCursor),
    ValueRunGapSwap(ValueRunGapSwapCursor),
    ValueRunRelease(ValueRunReleaseCursor),
    ValueWindowCycle(ValueWindowCycleCursor),
    ValueBlockReassignment(ValueBlockReassignmentCursor),
    Empty,
}

impl AssignmentFamilyCursor {
    pub(super) fn recycle(self, state: &mut ScalarAssignmentState) {
        match self {
            Self::EntityValues(c) if c.kind == AssignmentMoveKind::Reassignment => {
                state.recycle_pressure(c.entities)
            }
            Self::OptionalAdjustment(c) => state.recycle_pressure(c.into_pressure_rows()),
            _ => {}
        }
    }

    pub(super) fn optional_entity_values<S, IsCompleted>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        mut is_completed: IsCompleted,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Self>
    where
        IsCompleted: FnMut(usize) -> bool,
    {
        let mut entities = super::assignment_candidate::ordered_entities(
            group,
            solution,
            |entity| {
                !state.is_required(entity)
                    && state.current_value(entity).is_none()
                    && !is_completed(entity)
            },
            stop,
        )?;
        rotate_positions(&mut entities, options.entity_offset, stop)?;
        Some(Self::entity_values(
            entities,
            options,
            AssignmentMoveKind::Optional,
            FastMap::default(),
        ))
    }

    pub(super) fn required_entity_values<S, ShouldStop>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut ShouldStop,
    ) -> Option<Self>
    where
        S: PlanningSolution,
        ShouldStop: Discovery,
    {
        let mut value_degrees = FastMap::default();
        let mut entities = if options.required_scarcity_ordering {
            required_entities_by_scarcity(
                group,
                solution,
                state,
                options,
                Some(&mut value_degrees),
                should_stop,
            )?
        } else {
            super::assignment_candidate::ordered_entities(
                group,
                solution,
                |entity_index| {
                    state.is_required(entity_index) && state.current_value(entity_index).is_none()
                },
                &mut || should_stop.poll(),
            )?
        };
        if should_stop.poll() {
            return None;
        }
        rotate_positions(&mut entities, options.entity_offset, should_stop)?;
        Some(Self::EntityValues(EntityValueCursor {
            entities,
            entity_pos: 0,
            values: Vec::new(),
            value_pos: 0,
            value_degrees,
            options,
            kind: AssignmentMoveKind::Required,
            pass: AssignmentPass::Direct,
        }))
    }

    pub(super) fn invalidate_required(&mut self, new_obligation: bool) {
        if let Self::EntityValues(cursor) = self {
            // Direct-pass degrees describe the opening demand, not remaining
            // demand. Only the live support order depends on this placement.
            if !new_obligation && cursor.pass == AssignmentPass::Direct {
                cursor.pass = AssignmentPass::RefreshSupport;
                cursor.entity_pos = 0;
                cursor.values.clear();
                cursor.value_pos = 0;
                return;
            }
        }
        *self = Self::Empty;
    }

    /* Carries an entity-value cursor past a finished placement; any other
    family reopens against the committed state. */
    pub(super) fn resume_after_placement(&mut self, placed: usize) {
        match self {
            Self::EntityValues(cursor) => cursor.resume_after_placement(placed),
            Self::Empty => {}
            _ => *self = Self::Empty,
        }
    }

    pub(super) fn reassignment<S: PlanningSolution>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        work: &mut impl crate::stats::choice::Observe,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        let mut entities =
            state.pressure_order(group, solution, false, options.entity_offset, work, stop)?;
        let support = if state.guide_penalties {
            let Some(support) = super::assignment_scarcity::available_support(
                group,
                solution,
                state,
                &entities,
                options.value_candidate_limit,
                work,
                stop,
            ) else {
                state.recycle_pressure(entities);
                return None;
            };
            support
        } else {
            FastMap::default()
        };
        if state.guide_penalties
            && promote_penalty(&mut entities, group.target.descriptor_index, work, stop).is_none()
        {
            state.recycle_pressure(entities);
            return None;
        }
        Some(Self::entity_values(
            entities,
            options,
            AssignmentMoveKind::Reassignment,
            support,
        ))
    }

    fn entity_values(
        entities: Vec<usize>,
        options: ScalarAssignmentMoveOptions,
        kind: AssignmentMoveKind,
        value_degrees: FastMap<usize, usize>,
    ) -> Self {
        Self::EntityValues(EntityValueCursor {
            entities,
            entity_pos: 0,
            values: Vec::new(),
            value_pos: 0,
            value_degrees,
            options,
            kind,
            pass: AssignmentPass::Direct,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AssignmentMoveFamily {
    Required,
    Capacity,
    ValueRunGapSwap,
    ValueRunRelease,
    SequenceWindow,
    Rematch,
    AugmentingRematch,
    Swap,
    PairedReassignment,
    ValueWindowSwap,
    ValueLongWindowSwap,
    ValueWindowCycle,
    ValueBlockReassignment,
    Reassignment,
    OptionalTransfer,
    OptionalAssign,
    OptionalRelease,
    EjectionReinsert,
    Done,
}

pub(crate) const FAMILY_COUNT: usize = AssignmentMoveFamily::Done as usize;

impl AssignmentMoveFamily {
    pub(super) fn take_next(&mut self) -> Option<Self> {
        let current = *self;
        *self = match current {
            Self::Required => Self::Capacity,
            Self::Capacity => Self::ValueRunGapSwap,
            Self::ValueRunGapSwap => Self::ValueRunRelease,
            Self::ValueRunRelease => Self::SequenceWindow,
            Self::SequenceWindow => Self::Rematch,
            Self::Rematch => Self::AugmentingRematch,
            Self::AugmentingRematch => Self::Swap,
            Self::Swap => Self::PairedReassignment,
            Self::PairedReassignment => Self::ValueWindowSwap,
            Self::ValueWindowSwap => Self::ValueLongWindowSwap,
            Self::ValueLongWindowSwap => Self::ValueBlockReassignment,
            Self::ValueBlockReassignment => Self::ValueWindowCycle,
            Self::ValueWindowCycle => Self::Reassignment,
            Self::Reassignment => Self::OptionalTransfer,
            Self::OptionalTransfer => Self::OptionalAssign,
            Self::OptionalAssign => Self::OptionalRelease,
            Self::OptionalRelease => Self::EjectionReinsert,
            Self::EjectionReinsert | Self::Done => Self::Done,
        };
        (current != Self::Done).then_some(current)
    }

    pub(super) fn range(start: Self, stop_after: Self) -> Vec<Self> {
        let mut cursor = start;
        let mut families = Vec::new();
        while let Some(family) = cursor.take_next() {
            families.push(family);
            if family == stop_after {
                break;
            }
        }
        families
    }
}

fn promote_penalty(
    rows: &mut [usize],
    descriptor: usize,
    work: &mut impl crate::stats::choice::Observe,
    stop: &mut impl FnMut() -> bool,
) -> Option<()> {
    use crate::phase::control::GENERATION_POLL_INTERVAL as CHUNK;
    for (index, chunk) in rows.chunks(CHUNK).enumerate() {
        if index != 0 && (stop() || work.stopped()) {
            return None;
        }
        let Some(penalties) = work
            .ledger()
            .and_then(|w| w.penalties.active(descriptor))
            .filter(|set| !set.is_empty())
        else {
            break;
        };
        if let Some(pos) = chunk.iter().position(|row| penalties.contains(row)) {
            let first = index * CHUNK + pos;
            return rotate_positions(&mut rows[..=first], first, &mut || stop() || work.stopped());
        }
    }
    Some(())
}
