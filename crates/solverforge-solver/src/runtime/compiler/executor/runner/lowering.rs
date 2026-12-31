//! Lowering from one frozen graph phase into retained executable runner state.
//!
//! This is deliberately structural: it does not bind a list source, invoke a
//! provider, or inspect a working solution. Reached execution owns those
//! operations in the runner and shared kernels.

use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{ParseableScore, Score};

use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::runtime::compiler::{
    CompiledAcceptorForagerSelector, CompiledLocalSearch, CompiledRuntimeExtension,
    CompiledRuntimePhase, DefaultLocalSearchEligibility, DefaultRuntimeBindings, RuntimeConfig,
};
use crate::runtime_build_error::{RuntimeBuildError, RuntimeBuildResult};

use super::super::local_search::{lower_default_selector_union, lower_selector};
use super::super::prepared::prepare_construction;
use super::super::trace::{extension_plan, prepared_construction_plan};
use super::super::{PreparedConstruction, PreparedListSlot, PreparedRuntimePhase};
use super::local_search::{RuntimeLocalSearch, SelectorBinding};
use super::{RunnerPhase, RunnerPhaseOutcome, SearchTrace};

pub(super) fn lower_runner_phase<S, V, DM, IDM, Extension, C: RuntimeConfig>(
    phase_index: usize,
    registration: PreparedRuntimePhase<Vec<PreparedListSlot>, Extension>,
    declared: CompiledRuntimePhase<S, V, DM, IDM>,
    solver_config: &mut C,
    mandatory_bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    first_omitted: &mut Option<usize>,
) -> RuntimeBuildResult<(
    PreparedRuntimePhase<PreparedConstruction<S, V, DM, IDM, C::Construction>, Extension>,
    RunnerPhase<S, V, DM, IDM>,
)>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    match (registration, declared) {
        (
            PreparedRuntimePhase::Construction(slots),
            CompiledRuntimePhase::Construction(declared),
        ) => {
            let construction =
                prepare_construction(declared, solver_config.construction(phase_index), slots);
            let declaration = prepared_construction_plan(&construction);
            Ok((
                PreparedRuntimePhase::Construction(construction),
                RunnerPhase::Construction {
                    phase_index,
                    declaration: Some(declaration),
                    outcome: RunnerPhaseOutcome::Pending,
                },
            ))
        }
        (PreparedRuntimePhase::LocalSearch(value), CompiledRuntimePhase::LocalSearch(declared)) => {
            let (local_search, trace) = lower_local_search(
                declared,
                solver_config,
                mandatory_bindings,
                phase_index,
                first_omitted,
            )?;
            Ok((
                PreparedRuntimePhase::LocalSearch(value),
                RunnerPhase::LocalSearch {
                    phase_index,
                    trace,
                    local_search,
                    outcome: RunnerPhaseOutcome::Pending,
                },
            ))
        }
        (PreparedRuntimePhase::Extension(value), CompiledRuntimePhase::Extension(extension)) => {
            Ok((
                PreparedRuntimePhase::Extension(value),
                RunnerPhase::Extension {
                    phase_index,
                    declaration: Some(extension_plan(extension_trace_kind(&extension))),
                    outcome: RunnerPhaseOutcome::Pending,
                },
            ))
        }
        (PreparedRuntimePhase::DefaultRuntime(value), CompiledRuntimePhase::DefaultRuntime) => {
            let local_search = match (
                mandatory_bindings.local_search_plan.as_ref(),
                mandatory_bindings
                    .local_search_policy
                    .eligibility::<S>(solver_config.termination()),
            ) {
                (Some(plan), DefaultLocalSearchEligibility::Eligible) => {
                    // A sibling phase may have satisfied the solver-wide request.
                    let resolved = solver_config.root().search_policy.filter(|policy| {
                        *policy != solverforge_config::SearchPolicy::Adaptive
                            || mandatory_bindings.default_eligible()
                    });
                    *first_omitted = Some(phase_index);
                    Some(RuntimeLocalSearch::AcceptorForager {
                        selector: SelectorBinding::Omitted {
                            first: true,
                            policy: resolved,
                        },
                        components: plan.components,
                        score_tie_break: solverforge_config::ScoreTieBreak::Random,
                        random_seed: solver_config.root().resolved_random_seed(),
                    })
                }
                (None, _)
                | (Some(_), DefaultLocalSearchEligibility::IneligibleWithoutEffectiveTermination) => {
                    None
                }
            };
            Ok((
                PreparedRuntimePhase::DefaultRuntime(value),
                RunnerPhase::DefaultRuntime {
                    phase_index,
                    local_search,
                    construction_execution: None,
                    outcome: RunnerPhaseOutcome::Pending,
                },
            ))
        }
        _ => Err(RuntimeBuildError::Preparation {
            phase_index,
            message: "prepared runtime phase no longer matches its frozen declaration".to_string(),
        }),
    }
}

fn lower_local_search<S, V, DM, IDM>(
    local_search: CompiledLocalSearch<S, V, DM, IDM>,
    solver_config: &impl RuntimeConfig,
    mandatory: &DefaultRuntimeBindings<S, V, DM, IDM>,
    phase_index: usize,
    first_omitted: &mut Option<usize>,
) -> RuntimeBuildResult<(RuntimeLocalSearch<S, V, DM, IDM>, SearchTrace)>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    let config = solver_config.local_search(phase_index);
    match local_search {
        CompiledLocalSearch::AcceptorForager {
            resolved_policy,
            selector,
        } => {
            let (selector, trace) = match selector {
                CompiledAcceptorForagerSelector::Explicit(selector) => {
                    let eligibility = selector.eligibility_facts();
                    let selector = SelectorBinding::Owned(
                        lower_selector(solver_config, selector)
                            .map_err(|error| lowering_error(phase_index, error))?
                            .with_policy(resolved_policy, false),
                    );
                    (
                        selector,
                        SearchTrace::Explicit {
                            resolved_policy,
                            eligibility,
                        },
                    )
                }
                CompiledAcceptorForagerSelector::OmittedDefault => {
                    mandatory.local_search_plan.as_ref().ok_or_else(|| {
                        RuntimeBuildError::Preparation {
                            phase_index,
                            message:
                                "omitted local-search selector retained no frozen default plan"
                                    .to_string(),
                        }
                    })?;
                    (
                        SelectorBinding::Omitted {
                            first: *first_omitted.get_or_insert(phase_index) == phase_index,
                            policy: resolved_policy,
                        },
                        SearchTrace::Omitted { resolved_policy },
                    )
                }
            };
            Ok((
                RuntimeLocalSearch::AcceptorForager {
                    selector,
                    components: mandatory.local_search_components,
                    score_tie_break: config.score_tie_break,
                    random_seed: solver_config.root().resolved_random_seed(),
                },
                trace,
            ))
        }
        CompiledLocalSearch::VariableNeighborhoodDescent { neighborhoods } => {
            let neighborhoods = neighborhoods
                .into_iter()
                .map(|neighborhood| {
                    lower_selector(solver_config, neighborhood)
                        .map_err(|error| lowering_error(phase_index, error))
                })
                .collect::<RuntimeBuildResult<Vec<_>>>()?;
            Ok((
                RuntimeLocalSearch::VariableNeighborhoodDescent {
                    neighborhoods,
                    score_tie_break: config.score_tie_break,
                },
                SearchTrace::Descent,
            ))
        }
    }
}

/// Consume the frozen nodes only after every phase has recorded its eligibility.
pub(super) fn lower_omitted_selector<S, V, DM, IDM>(
    mandatory: &mut DefaultRuntimeBindings<S, V, DM, IDM>,
    solver_config: &impl RuntimeConfig,
    phase_index: usize,
) -> RuntimeBuildResult<super::RuntimeNeighborhoodState<S, V, DM, IDM>>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    let plan = mandatory
        .local_search_plan
        .as_ref()
        .expect("omitted phase validated its plan");
    lower_default_selector_union(
        solver_config,
        plan.selection_order,
        plan.family_weights(),
        std::mem::take(&mut mandatory.local_search_nodes),
    )
    .map_err(|error| lowering_error(phase_index, error))
}

fn extension_trace_kind(extension: &CompiledRuntimeExtension) -> &'static str {
    match extension {
        CompiledRuntimeExtension::Custom => "custom",
        CompiledRuntimeExtension::Partitioned => "partitioned_search",
    }
}

fn lowering_error(
    phase_index: usize,
    error: super::super::local_search::RuntimeLocalSearchLoweringError,
) -> RuntimeBuildError {
    RuntimeBuildError::Preparation {
        phase_index,
        message: error.message().to_string(),
    }
}
