//! Lowering from one frozen graph phase into retained executable runner state.
//!
//! This is deliberately structural: it does not bind a list source, invoke a
//! provider, or inspect a working solution. Reached execution owns those
//! operations in the runner and shared kernels.

use std::fmt::Debug;

use solverforge_config::SolverConfig;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{ParseableScore, Score};

use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::runtime::compiler::{
    CompiledAcceptorForagerSelector, CompiledLocalSearch, CompiledRuntimeExtension,
    CompiledRuntimePhase, DefaultLocalSearchEligibility, DefaultRuntimeBindings,
};
use crate::runtime_build_error::{RuntimeBuildError, RuntimeBuildResult};
use crate::stats::CandidateTracePhasePlan;

use super::super::local_search::{lower_default_selector_union, lower_selector};
use super::super::prepared::prepare_construction;
use super::super::trace::{extension_plan, local_search_config_plan, prepared_construction_plan};
use super::super::{PreparedConstruction, PreparedListSlot, PreparedRuntimePhase};
use super::local_search::{RuntimeLocalSearch, SelectorBinding};
use super::{RunnerPhase, RunnerPhaseOutcome};

pub(super) fn lower_runner_phase<S, V, DM, IDM, Extension>(
    phase_index: usize,
    registration: PreparedRuntimePhase<Vec<PreparedListSlot>, Extension>,
    declared: CompiledRuntimePhase<S, V, DM, IDM>,
    solver_config: &mut SolverConfig,
    mandatory_bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    first_omitted: &mut Option<usize>,
) -> RuntimeBuildResult<(
    PreparedRuntimePhase<PreparedConstruction<S, V, DM, IDM>, Extension>,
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
            let solverforge_config::PhaseConfig::ConstructionHeuristic(config) =
                &mut solver_config.phases[phase_index]
            else {
                unreachable!("construction must retain its configured phase index")
            };
            let construction = prepare_construction(declared, std::mem::take(config), slots);
            let declaration = prepared_construction_plan(&construction);
            Ok((
                PreparedRuntimePhase::Construction(construction),
                RunnerPhase::Construction {
                    phase_index,
                    declaration,
                    outcome: RunnerPhaseOutcome::Pending,
                },
            ))
        }
        (PreparedRuntimePhase::LocalSearch(value), CompiledRuntimePhase::LocalSearch(declared)) => {
            let (local_search, declaration) = lower_local_search(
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
                    declaration,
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
                    declaration: extension_plan(extension_trace_kind(&extension)),
                    outcome: RunnerPhaseOutcome::Pending,
                },
            ))
        }
        (PreparedRuntimePhase::DefaultRuntime(value), CompiledRuntimePhase::DefaultRuntime) => {
            let (local_search, local_search_declaration) = match (
                mandatory_bindings.local_search_plan.as_ref(),
                mandatory_bindings
                    .local_search_policy
                    .eligibility::<S>(solver_config),
            ) {
                (Some(plan), DefaultLocalSearchEligibility::Eligible) => {
                    let mut declaration = plan.candidate_trace_plan();
                    let (eligible, report) = mandatory_bindings.default_eligibility_report();
                    // A sibling phase may have satisfied the solver-wide request.
                    let resolved = solver_config.search_policy.filter(|policy| {
                        eligible || *policy != solverforge_config::SearchPolicy::Adaptive
                    });
                    super::phase_plan::insert_attribute(
                        &mut declaration,
                        "selector_eligibility",
                        report,
                    );
                    *first_omitted = Some(phase_index);
                    (
                        Some(RuntimeLocalSearch::AcceptorForager {
                            phase_termination: None,
                            selector: SelectorBinding::Omitted {
                                first: true,
                                policy: resolved,
                            },
                            components: plan.components,
                            acceptor: None,
                            forager: None,
                            score_tie_break: solverforge_config::ScoreTieBreak::Random,
                            random_seed: solver_config.resolved_random_seed(),
                            move_thread_count: solver_config.move_thread_count.clone(),
                        }),
                        Some(policy_plan(
                            declaration,
                            solver_config,
                            phase_index,
                            resolved,
                        )),
                    )
                }
                (None, _)
                | (Some(_), DefaultLocalSearchEligibility::IneligibleWithoutEffectiveTermination) => {
                    (None, None)
                }
            };
            Ok((
                PreparedRuntimePhase::DefaultRuntime(value),
                RunnerPhase::DefaultRuntime {
                    phase_index,
                    local_search,
                    local_search_declaration,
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
    solver_config: &SolverConfig,
    mandatory: &DefaultRuntimeBindings<S, V, DM, IDM>,
    phase_index: usize,
    first_omitted: &mut Option<usize>,
) -> RuntimeBuildResult<(RuntimeLocalSearch<S, V, DM, IDM>, CandidateTracePhasePlan)>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    match local_search {
        CompiledLocalSearch::AcceptorForager {
            config,
            acceptor,
            forager,
            selector,
        } => {
            let eligibility = match &selector {
                CompiledAcceptorForagerSelector::Explicit(graph) => graph.eligibility_report(),
                CompiledAcceptorForagerSelector::OmittedDefault => {
                    mandatory.default_eligibility_report().1
                }
            };
            let (selector, omitted_plan) = match selector {
                CompiledAcceptorForagerSelector::Explicit(selector) => (
                    SelectorBinding::Owned(
                        lower_selector(solver_config, selector)
                            .map_err(|error| lowering_error(phase_index, error))?
                            .with_policy(config.search_policy, false),
                    ),
                    None,
                ),
                CompiledAcceptorForagerSelector::OmittedDefault => {
                    let plan = mandatory.local_search_plan.as_ref().ok_or_else(|| {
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
                            policy: config.search_policy,
                        },
                        Some(plan),
                    )
                }
            };
            let mut declaration =
                local_search_config_plan(&config, mandatory.local_search_components, omitted_plan);
            if !eligibility.is_empty() {
                super::phase_plan::insert_attribute(
                    &mut declaration,
                    "selector_eligibility",
                    eligibility,
                );
            }
            Ok((
                RuntimeLocalSearch::AcceptorForager {
                    phase_termination: config.termination,
                    selector,
                    components: mandatory.local_search_components,
                    acceptor,
                    forager,
                    score_tie_break: config.score_tie_break,
                    random_seed: solver_config.resolved_random_seed(),
                    move_thread_count: solver_config.move_thread_count.clone(),
                },
                policy_plan(
                    declaration,
                    solver_config,
                    phase_index,
                    config.search_policy,
                ),
            ))
        }
        CompiledLocalSearch::VariableNeighborhoodDescent {
            config,
            neighborhoods,
        } => {
            let neighborhoods = neighborhoods
                .into_iter()
                .map(|neighborhood| {
                    lower_selector(solver_config, neighborhood)
                        .map_err(|error| lowering_error(phase_index, error))
                })
                .collect::<RuntimeBuildResult<Vec<_>>>()?;
            let declaration =
                local_search_config_plan(&config, mandatory.local_search_components, None);
            Ok((
                RuntimeLocalSearch::VariableNeighborhoodDescent {
                    phase_termination: config.termination,
                    neighborhoods,
                    score_tie_break: config.score_tie_break,
                },
                policy_plan(
                    declaration,
                    solver_config,
                    phase_index,
                    config.search_policy,
                ),
            ))
        }
    }
}

/// Consume the frozen nodes only after every phase has recorded its eligibility.
pub(super) fn lower_omitted_selector<S, V, DM, IDM>(
    mandatory: &mut DefaultRuntimeBindings<S, V, DM, IDM>,
    solver_config: &SolverConfig,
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

/// Keep the resolved choice distinct from its source: a solver-wide request
/// can skip an incompatible phase while still adapting a later one.
fn policy_plan(
    mut plan: CandidateTracePhasePlan,
    solver: &SolverConfig,
    index: usize,
    resolved: Option<solverforge_config::SearchPolicy>,
) -> CandidateTracePhasePlan {
    use super::phase_plan::insert_attribute;
    use solverforge_config::{PhaseConfig, SearchPolicy};
    let requested = match solver.phases.get(index) {
        Some(PhaseConfig::LocalSearch(ls)) => ls.search_policy,
        _ => None,
    };
    let active = resolved == Some(SearchPolicy::Adaptive);
    let reason = match (requested, solver.search_policy) {
        (Some(_), _) => "phase_request",
        (None, Some(SearchPolicy::Adaptive)) if !active => "incompatible_selector",
        (None, Some(_)) => "solver_request",
        (None, None) => "not_qualified",
    };
    insert_attribute(
        &mut plan,
        "search_policy",
        if active { "adaptive" } else { "static" }.into(),
    );
    insert_attribute(&mut plan, "search_policy_reason", reason.into());
    plan
}

fn extension_trace_kind(extension: &CompiledRuntimeExtension) -> &'static str {
    match extension {
        CompiledRuntimeExtension::Custom { .. } => "custom",
        CompiledRuntimeExtension::Partitioned { .. } => "partitioned_search",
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
