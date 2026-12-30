//! Hands the selector benchmark the retained state a compiled solve runs.
//!
//! Both handoffs consume a runner that `try_new` already lowered and
//! prepared. They move out existing state; nothing here lowers, prepares,
//! or rebuilds a selector or a construction placer.

use std::fmt::Debug;

use solverforge_config::ConstructionHeuristicConfig;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;

use crate::builder::{RuntimeScalarSlot, VariableSlot};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::construction::{ScalarConstructionSchedule, ScalarOrMixedSlotOrder};

use super::super::local_search::{
    ProviderExecutionResources, ProviderPhase, RuntimeNeighborhoodState,
};
use super::super::{PreparedConstruction, PreparedRuntimePhase};
use super::local_search::{RuntimeLocalSearch, SelectorBinding};
use super::{CompiledRuntimePhaseRunner, RunnerPhase};
use crate::runtime::compiler::{RepairDeclarations, RuntimeSource};

impl<S, V, DM, IDM> ProviderExecutionResources<S, V, DM, IDM> {
    pub(crate) fn bind(&mut self) -> ProviderPhase<'_, S, V, DM, IDM> {
        self.state.bind(
            &self.providers,
            RepairDeclarations {
                config: Some(&self.config),
                defaults: self.defaults.as_ref(),
            },
        )
    }
}

/// The frozen input of one descriptor-placement scalar construction phase.
pub(crate) struct ScalarConstructionHandoff<S> {
    pub(crate) config: ConstructionHeuristicConfig,
    pub(crate) scalar_slots: Vec<RuntimeScalarSlot<S>>,
    pub(crate) slot_order: Vec<ScalarOrMixedSlotOrder>,
}

impl<S, V, DM, IDM, H> CompiledRuntimePhaseRunner<S, V, DM, IDM, H>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<
        S,
        V,
        DM,
        IDM,
        Providers = crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    >,
{
    /// Moves out the first phase's lowered acceptor/forager neighborhood and
    /// the solve's provider resources, or `None` when the first phase is not
    /// an explicit acceptor/forager local search.
    pub(crate) fn into_first_local_search(
        self,
    ) -> Option<(
        RuntimeNeighborhoodState<S, V, DM, IDM>,
        ProviderExecutionResources<S, V, DM, IDM>,
    )> {
        match self.phases.into_iter().next()? {
            RunnerPhase::LocalSearch {
                local_search: RuntimeLocalSearch::AcceptorForager { selector, .. },
                ..
            } => {
                let Some(solverforge_config::PhaseConfig::LocalSearch(config)) =
                    self.config.phases.into_iter().next()
                else {
                    unreachable!("first configured phase was local search")
                };
                let selector = match selector {
                    SelectorBinding::Owned(selector) => selector,
                    SelectorBinding::Omitted { policy, .. } => self
                        .omitted_selector
                        .expect("runner lowered the omitted selector")
                        .with_policy(policy, true),
                };
                Some((
                    selector,
                    ProviderExecutionResources {
                        providers: self.source.into_providers(),
                        state: self.provider_state,
                        defaults: self.mandatory_bindings.local_search_plan,
                        config,
                    },
                ))
            }
            _ => None,
        }
    }

    /// Moves out the first phase's prepared scalar construction, or `None`
    /// when the first phase is not a descriptor-placement scalar construction.
    pub(crate) fn into_first_scalar_construction(self) -> Option<ScalarConstructionHandoff<S>> {
        match self.prepared_phases.into_iter().next()? {
            PreparedRuntimePhase::Construction(PreparedConstruction::ScalarOrMixed {
                config,
                schedule: ScalarConstructionSchedule::DescriptorPlacement,
                slot_order,
                ..
            }) => {
                let mut variables = self.source.into_providers().into_variables().into_iter();
                let mut next = 0;
                let scalar_slots = slot_order
                    .iter()
                    .map(|entry| {
                        let ScalarOrMixedSlotOrder::Scalar {
                            construction_slot_index: index,
                        } = *entry
                        else {
                            unreachable!("descriptor placement contains only scalar declarations")
                        };
                        let variable = variables
                            .nth(index - next)
                            .expect("ordered scalar declaration");
                        next = index + 1;
                        match variable {
                            VariableSlot::Scalar(slot) => RuntimeScalarSlot::Static(slot),
                            VariableSlot::DynamicScalar(slot) => RuntimeScalarSlot::Dynamic(slot),
                            _ => unreachable!("scalar declaration"),
                        }
                    })
                    .collect();
                Some(ScalarConstructionHandoff {
                    config,
                    scalar_slots,
                    slot_order,
                })
            }
            _ => None,
        }
    }
}
