use solverforge_core::domain::PlanningSolution;

use super::assignment_block::{
    ValueBlockReassignmentCursor, ValueLongWindowCursor, ValueWindowCursor,
};
use super::assignment_candidate::{order_candidates, ScalarAssignmentMoveOptions};
use super::assignment_cycle::CycleWindowCursor;
use super::assignment_entity::{
    AssignmentMoveKind, CapacityCursor, EntityValueCursor, OptionalAdjustmentCursor,
};
use super::assignment_pair::PairWindowCursor;
use super::assignment_scarcity::{required_entities_by_scarcity, required_value_degrees};
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_cycle::ValueWindowCycleCursor;
use super::assignment_value_release::ValueRunReleaseCursor;
use super::assignment_value_run::ValueRunGapSwapCursor;
use crate::builder::ScalarAssignmentBinding;
use solverforge_core::fast_hash::FastMap;

pub(super) enum AssignmentFamilyCursor {
    EntityValues(EntityValueCursor),
    Capacity(CapacityCursor),
    OptionalAdjustment(OptionalAdjustmentCursor),
    PairWindow(PairWindowCursor),
    CycleWindow(CycleWindowCursor),
    ValueWindow(ValueWindowCursor),
    ValueLongWindow(ValueLongWindowCursor),
    ValueRunGapSwap(ValueRunGapSwapCursor),
    ValueRunRelease(ValueRunReleaseCursor),
    ValueWindowCycle(ValueWindowCycleCursor),
    ValueBlockReassignment(ValueBlockReassignmentCursor),
    Empty,
}

impl AssignmentFamilyCursor {
    pub(super) fn optional_entity_values<S, IsCompleted>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        mut is_completed: IsCompleted,
    ) -> Self
    where
        IsCompleted: FnMut(usize) -> bool,
    {
        let entities = super::assignment_candidate::ordered_entities(group, solution, |entity| {
            !state.is_required(entity)
                && state.current_value(entity).is_none()
                && !is_completed(entity)
        });
        Self::entity_values(entities, options, AssignmentMoveKind::Optional, None)
    }

    pub(super) fn required_entity_values<S, ShouldStop>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut ShouldStop,
    ) -> Option<Self>
    where
        S: PlanningSolution,
        ShouldStop: FnMut() -> bool,
    {
        let mut entities = if options.required_scarcity_ordering {
            required_entities_by_scarcity(
                group,
                solution,
                state,
                options.value_candidate_limit,
                should_stop,
            )?
        } else {
            super::assignment_candidate::ordered_entities(group, solution, |entity_index| {
                state.is_required(entity_index) && state.current_value(entity_index).is_none()
            })
        };
        if should_stop() {
            return None;
        }
        order_candidates(&mut entities, options);
        let value_degrees = if options.required_scarcity_ordering {
            required_value_degrees(
                group,
                solution,
                &entities,
                options.value_candidate_limit,
                should_stop,
            )?
        } else {
            FastMap::default()
        };
        Some(Self::EntityValues(EntityValueCursor {
            entities,
            entity_pos: 0,
            values: Vec::new(),
            value_pos: 0,
            value_degrees,
            options,
            kind: AssignmentMoveKind::Required,
            augmenting: false,
        }))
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

    pub(super) fn entity_values(
        mut entities: Vec<usize>,
        options: ScalarAssignmentMoveOptions,
        kind: AssignmentMoveKind,
        penalties: Option<&solverforge_core::fast_hash::FastSet<usize>>,
    ) -> Self {
        order_candidates(&mut entities, options);
        if let Some(penalties) = penalties.filter(|set| !set.is_empty()) {
            if let Some(first) = entities.iter().position(|row| penalties.contains(row)) {
                entities[..=first].rotate_right(1);
            }
        }
        Self::EntityValues(EntityValueCursor {
            entities,
            entity_pos: 0,
            values: Vec::new(),
            value_pos: 0,
            value_degrees: FastMap::default(),
            options,
            kind,
            augmenting: false,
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
