mod apply;
mod metadata;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;
use std::borrow::Cow;

use smallvec::SmallVec;

use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::heuristic::r#move::{Move, MoveAffectedEntity, MoveTabuSignature};
use crate::stats::{CandidateTraceCoordinate, CandidateTraceIdentity};

use super::spec::RuntimeScalarRecipe;

/// Owned scalar move from the one typed/dynamic scalar leaf kernel.
pub(crate) struct RuntimeScalarMove<'a, S> {
    recipe: RuntimeScalarRecipe<'a, S>,
}

impl<S> std::fmt::Debug for RuntimeScalarMove<'_, S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeScalarMove")
            .field("family", &recipe_family(&self.recipe))
            .field("slot", &self.slot().id())
            .field("entity_indices", &recipe_entity_indices(&self.recipe))
            .finish()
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
}

impl<S> RuntimeScalarRecipe<'_, S> {
    fn entity_slices(&self) -> (&[usize], &[usize]) {
        match self {
            Self::PillarSwap {
                entity_indices,
                split,
                ..
            } => entity_indices.split_at(*split),
            _ => (recipe_entity_indices(self), &[]),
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
        recipe_entity_indices(&self.recipe)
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
                    .chain(std::iter::once(CandidateTraceCoordinate::from(*to_value))),
            ),
            RuntimeScalarRecipe::PillarSwap { .. } => {
                let (left, right) = self.recipe.entity_slices();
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
        let (left, right) = self.recipe.entity_slices();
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

// Keep sampled order. Only unordered metadata such as swap tabu keys canonicalizes it.
fn recipe_entity_indices<'r, S>(recipe: &'r RuntimeScalarRecipe<'_, S>) -> &'r [usize] {
    match recipe {
        RuntimeScalarRecipe::Change { entity_index, .. } => std::slice::from_ref(entity_index),
        RuntimeScalarRecipe::Swap { entity_indices, .. } => entity_indices,
        RuntimeScalarRecipe::PillarChange { entity_indices, .. }
        | RuntimeScalarRecipe::PillarSwap { entity_indices, .. }
        | RuntimeScalarRecipe::RuinRecreate { entity_indices, .. } => entity_indices,
    }
}
