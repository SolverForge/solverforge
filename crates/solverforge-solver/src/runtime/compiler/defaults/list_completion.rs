//! The list completion stage of the omitted-construction profile.

use std::fmt;

use solverforge_config::{ConstructionHeuristicConfig, ConstructionHeuristicType};
use solverforge_core::domain::PlanningSolution;

use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

use super::stages::{
    list_policies, DefaultConstructionReason, DefaultConstructionStage,
    DefaultConstructionStepKind, DefaultPreconstructionStage, ResolvedDefaultConstructionPlan,
    ResolvedDefaultConstructionStep,
};
use super::DefaultRuntimeBindings;
use crate::builder::context::RuntimeListSlot;

/// Resolves the list completion stage: one list cheapest insertion for every
/// list slot whose `needs_completion` entry is true, in binding order.
pub(crate) fn resolve_default_list_completion<S, V, DM, IDM>(
    bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    needs_completion: &[bool],
) -> ResolvedDefaultConstructionPlan
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let steps = bindings
        .list_slots
        .iter()
        .enumerate()
        .zip(needs_completion)
        .filter(|(_, &needs)| needs)
        .map(|((index, slot), _)| list_completion_step(index, &slot.bind(providers)))
        .collect();
    ResolvedDefaultConstructionPlan {
        stage: DefaultConstructionStage::Preconstruction(
            DefaultPreconstructionStage::ListCompletion,
        ),
        steps,
    }
}

fn list_completion_step<S, V, DM, IDM>(
    binding_index: usize,
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
) -> ResolvedDefaultConstructionStep
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let heuristic = ConstructionHeuristicType::ListCheapestInsertion;
    let target = slot.identity();
    ResolvedDefaultConstructionStep {
        kind: DefaultConstructionStepKind::ListCompletion,
        reason: DefaultConstructionReason::ListElementsRemainUnassigned,
        binding_index,
        config: ConstructionHeuristicConfig {
            max_group_owners: slot
                .element_group_policy()
                .is_explicit()
                .then_some(crate::list_groups::DEFAULT_GROUP_OWNERS),
            construction_heuristic_type: heuristic,
            ..Default::default()
        },
        required_only: false,
        target: Some(target),
        list_policies: Some(list_policies(slot)),
    }
}
