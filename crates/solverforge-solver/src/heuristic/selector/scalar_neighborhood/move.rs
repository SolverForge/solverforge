mod apply;
mod metadata;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;
use std::borrow::Cow;

use smallvec::SmallVec;

use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::heuristic::r#move::{Move, MoveAffectedEntity, MoveTabuSignature};
use crate::heuristic::selector::pillar_support::PillarRows;
use crate::stats::{CandidateTraceCoordinate, CandidateTraceIdentity};

use super::spec::RuntimeScalarRecipe;

/// Scalar move from the one typed/dynamic scalar leaf kernel.
pub(crate) struct RuntimeScalarMove<'a, S> {
    recipe: RuntimeScalarRecipe<'a, S>,
}

impl<S> std::fmt::Debug for RuntimeScalarMove<'_, S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (primary, secondary) = self.entity_slices();
        let mut debug = formatter.debug_struct("RuntimeScalarMove");
        debug
            .field("family", &recipe_family(&self.recipe))
            .field("slot", &self.slot().id())
            .field("entity_indices", &primary);
        if !secondary.is_empty() {
            debug.field("right", &secondary);
        }
        debug.finish()
    }
}

impl<'a, S> RuntimeScalarMove<'a, S> {
    pub(crate) fn from_recipe(recipe: RuntimeScalarRecipe<'a, S>) -> Self {
        Self { recipe }
    }

    #[cfg(test)]
    pub(crate) fn into_recipe(self) -> RuntimeScalarRecipe<'a, S> {
        self.recipe
    }

    pub(crate) fn slot(&self) -> &ScalarSlotRef<'_, S> {
        recipe_slot(&self.recipe)
    }

    pub(crate) fn opening_id(&self) -> Option<usize> {
        match &self.recipe {
            RuntimeScalarRecipe::PillarChange { entity_indices, .. } => entity_indices.opening_id(),
            RuntimeScalarRecipe::PillarSwap { rows, .. } => rows.opening_id(),
            _ => None,
        }
    }

    /// Borrow the indexed pillar coordinates for one trial.
    pub(crate) fn resolve_pillar<'v>(
        &'v self,
        opening: &'v PillarRows<usize>,
    ) -> RuntimeScalarMove<'v, S> {
        RuntimeScalarMove::from_recipe(match &self.recipe {
            RuntimeScalarRecipe::PillarChange {
                slot,
                entity_indices,
                to_value,
            } => RuntimeScalarRecipe::PillarChange {
                slot: *slot,
                entity_indices: entity_indices.resolve(opening),
                to_value: *to_value,
            },
            RuntimeScalarRecipe::PillarSwap { slot, rows } => RuntimeScalarRecipe::PillarSwap {
                slot: *slot,
                rows: rows.resolve(opening),
            },
            _ => unreachable!("only indexed pillars have an opening"),
        })
    }

    /// Transfer the opening to the selected pillar without copying its rows.
    pub(crate) fn into_owned_pillar(self, opening: PillarRows<usize>) -> Self {
        Self::from_recipe(match self.recipe {
            RuntimeScalarRecipe::PillarChange {
                slot,
                entity_indices,
                to_value,
            } => RuntimeScalarRecipe::PillarChange {
                slot,
                entity_indices: entity_indices.into_owned(opening),
                to_value,
            },
            RuntimeScalarRecipe::PillarSwap { slot, rows } => RuntimeScalarRecipe::PillarSwap {
                slot,
                rows: rows.into_owned(opening),
            },
            _ => unreachable!("only indexed pillars have an opening"),
        })
    }

    /// Primary coordinates followed by the second pillar for a pillar swap.
    pub(crate) fn entity_slices(&self) -> (&[usize], &[usize]) {
        self.recipe.entity_slices()
    }
}

impl<S> RuntimeScalarRecipe<'_, S> {
    fn entity_slices(&self) -> (&[usize], &[usize]) {
        match self {
            Self::Change { entity_index, .. } => (std::slice::from_ref(entity_index), &[]),
            Self::Swap { entity_indices, .. } => (entity_indices, &[]),
            Self::PillarChange { entity_indices, .. } => (entity_indices, &[]),
            Self::PillarSwap { rows, .. } => rows.slices(),
            Self::RuinRecreate { entity_indices, .. } => (entity_indices, &[]),
        }
    }
}

/// Original values in recipe order. The move retains the entity indices.
#[derive(Debug)]
pub(crate) enum RuntimeScalarMoveUndo {
    Change(Option<usize>),
    Swap([Option<usize>; 2]),
    Many(SmallVec<[Option<usize>; 8]>),
}

impl<S> Move<S> for RuntimeScalarMove<'_, S>
where
    S: PlanningSolution,
    S::Score: Score,
{
    type Undo = RuntimeScalarMoveUndo;

    fn is_doable<D: Director<S>>(&self, director: &D) -> bool {
        apply::is_doable(&self.recipe, director.working_solution())
    }

    fn do_move<D: Director<S>>(&self, director: &mut D) -> Self::Undo {
        apply::do_move(&self.recipe, director)
    }

    fn undo_move<D: Director<S>>(&self, director: &mut D, undo: Self::Undo) {
        apply::undo_move(&self.recipe, director, undo)
    }

    fn descriptor_index(&self) -> usize {
        self.slot().descriptor_index()
    }

    fn entity_indices(&self) -> &[usize] {
        self.entity_slices().0
    }

    fn variable_name(&self) -> &str {
        self.slot().variable_name()
    }

    fn telemetry_label(&self) -> &'static str {
        match self.recipe {
            RuntimeScalarRecipe::Change { .. } => "runtime_scalar_change",
            RuntimeScalarRecipe::Swap { .. } => "runtime_scalar_swap",
            RuntimeScalarRecipe::PillarChange { .. } => "runtime_scalar_pillar_change",
            RuntimeScalarRecipe::PillarSwap { .. } => "runtime_scalar_pillar_swap",
            RuntimeScalarRecipe::RuinRecreate { .. } => "runtime_scalar_ruin_recreate",
        }
    }

    fn tabu_signature<D: Director<S>>(&self, director: &D) -> Cow<'_, MoveTabuSignature> {
        Cow::Owned(metadata::tabu_signature(&self.recipe, director))
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        let slot = self.slot();
        let identity = match &self.recipe {
            RuntimeScalarRecipe::Change {
                entity_index,
                to_value,
                ..
            } => CandidateTraceIdentity::logical_move(
                slot.descriptor_index(),
                slot.variable_name(),
                "scalar_change",
                [
                    CandidateTraceCoordinate::from(*entity_index),
                    CandidateTraceCoordinate::from(*to_value),
                ],
            ),
            RuntimeScalarRecipe::Swap {
                entity_indices: [left_entity_index, right_entity_index],
                ..
            } => CandidateTraceIdentity::logical_move(
                slot.descriptor_index(),
                slot.variable_name(),
                "scalar_swap",
                [*left_entity_index, *right_entity_index],
            ),
            RuntimeScalarRecipe::PillarChange {
                entity_indices,
                to_value,
                ..
            } => CandidateTraceIdentity::logical_move(
                slot.descriptor_index(),
                slot.variable_name(),
                "scalar_pillar_change",
                entity_indices
                    .iter()
                    .copied()
                    .map(CandidateTraceCoordinate::from)
                    .chain(std::iter::once(CandidateTraceCoordinate::from(Some(
                        *to_value,
                    )))),
            ),
            RuntimeScalarRecipe::PillarSwap { .. } => {
                let (left, right) = self.entity_slices();
                CandidateTraceIdentity::logical_move(
                    slot.descriptor_index(),
                    slot.variable_name(),
                    "scalar_pillar_swap",
                    left.iter()
                        .copied()
                        .chain(std::iter::once(usize::MAX))
                        .chain(right.iter().copied())
                        .map(CandidateTraceCoordinate::from),
                )
            }
            RuntimeScalarRecipe::RuinRecreate { entity_indices, .. } => {
                CandidateTraceIdentity::logical_move(
                    slot.descriptor_index(),
                    slot.variable_name(),
                    "scalar_ruin_recreate",
                    entity_indices
                        .iter()
                        .copied()
                        .map(CandidateTraceCoordinate::from),
                )
            }
        };
        Some(identity)
    }

    fn for_each_affected_entity<V: FnMut(MoveAffectedEntity<'_>)>(&self, visitor: &mut V) {
        let descriptor_index = self.descriptor_index();
        let variable_name = self.variable_name();
        let (left, right) = self.entity_slices();
        for &entity_index in left.iter().chain(right) {
            visitor(MoveAffectedEntity {
                descriptor_index,
                entity_index,
                variable_name,
            });
        }
    }
}

pub(super) fn recipe_slot<'a, S>(
    recipe: &'a RuntimeScalarRecipe<'_, S>,
) -> &'a ScalarSlotRef<'a, S> {
    match recipe {
        RuntimeScalarRecipe::Change { slot, .. }
        | RuntimeScalarRecipe::Swap { slot, .. }
        | RuntimeScalarRecipe::PillarChange { slot, .. }
        | RuntimeScalarRecipe::PillarSwap { slot, .. }
        | RuntimeScalarRecipe::RuinRecreate { slot, .. } => slot,
    }
}

fn recipe_family<S>(recipe: &RuntimeScalarRecipe<'_, S>) -> &'static str {
    match recipe {
        RuntimeScalarRecipe::Change { .. } => "change",
        RuntimeScalarRecipe::Swap { .. } => "swap",
        RuntimeScalarRecipe::PillarChange { .. } => "pillar_change",
        RuntimeScalarRecipe::PillarSwap { .. } => "pillar_swap",
        RuntimeScalarRecipe::RuinRecreate { .. } => "ruin_recreate",
    }
}
