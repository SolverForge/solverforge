//! A runner phase's position and its candidate-trace plan with the outcome
//! it reached.

use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;

use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::stats::CandidateTracePhasePlan;
use crate::CandidateTracePhaseAttribute;

use super::super::trace::{
    default_construction_plan, effective_accepted_count_limit, extension_plan,
    local_search_config_plan, phase_with_outcome, prepared_construction_plan,
};
use super::local_search::{RuntimeLocalSearch, SelectorBinding};
use super::{
    CompiledRuntimePhaseRunner, DefaultRuntimeBindings, Eligibility, PreparedConstruction,
    PreparedRuntimePhase, RunnerPhase, RuntimeConfig, RuntimeExtensionInstance, RuntimeSource,
};
use solverforge_config::SearchPolicy;

pub(super) enum SearchTrace {
    Explicit {
        resolved_policy: Option<SearchPolicy>,
        eligibility: Eligibility,
    },
    Omitted {
        resolved_policy: Option<SearchPolicy>,
    },
    Descent,
}

impl<S, V, DM, IDM> RunnerPhase<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    pub(super) fn phase_index(&self) -> usize {
        match self {
            Self::Construction { phase_index, .. }
            | Self::LocalSearch { phase_index, .. }
            | Self::Extension { phase_index, .. }
            | Self::DefaultRuntime { phase_index, .. } => *phase_index,
        }
    }

    pub(super) fn candidate_trace_plan<C: RuntimeConfig, P, T>(
        &self,
        config: &C,
        prepared: &PreparedRuntimePhase<
            PreparedConstruction<S, V, DM, IDM, C::Construction>,
            RuntimeExtensionInstance<P, T>,
        >,
        defaults: &DefaultRuntimeBindings<S, V, DM, IDM>,
        omitted: &Eligibility,
    ) -> CandidateTracePhasePlan {
        match self {
            Self::LocalSearch {
                phase_index,
                trace,
                local_search,
                outcome,
            } => {
                let local = config.local_search(*phase_index);
                let (resolved, eligibility, plan) = match trace {
                    SearchTrace::Explicit {
                        resolved_policy,
                        eligibility,
                    } => (*resolved_policy, Some(eligibility), None),
                    SearchTrace::Omitted { resolved_policy } => (
                        *resolved_policy,
                        Some(omitted),
                        defaults.local_search_plan.as_ref(),
                    ),
                    SearchTrace::Descent => (local.search_policy, None, None),
                };
                let mut declaration = local_search_config_plan(
                    local,
                    resolved,
                    defaults.local_search_components,
                    plan,
                );
                if let Some(facts) = eligibility {
                    add_eligibility(&mut declaration, facts);
                }
                let mut declaration =
                    policy_plan(declaration, config, local.search_policy, resolved);
                insert_attribute(
                    &mut declaration,
                    "forager_accepted_count_limit",
                    accepted_count_limit(local_search, local),
                );
                phase_with_outcome(*phase_index, outcome.trace_label(), declaration)
            }
            Self::Construction {
                phase_index,
                outcome,
            } => {
                let PreparedRuntimePhase::Construction(construction) = prepared else {
                    unreachable!("prepared construction phase must match its runner")
                };
                phase_with_outcome(
                    *phase_index,
                    outcome.trace_label(),
                    prepared_construction_plan(construction),
                )
            }
            Self::Extension {
                phase_index,
                outcome,
            } => {
                let PreparedRuntimePhase::Extension(extension) = prepared else {
                    unreachable!("prepared extension phase must match its runner")
                };
                let kind = match extension {
                    RuntimeExtensionInstance::Custom(_) => "custom",
                    RuntimeExtensionInstance::Partitioned(_) => "partitioned_search",
                };
                phase_with_outcome(*phase_index, outcome.trace_label(), extension_plan(kind))
            }
            Self::DefaultRuntime {
                phase_index,
                local_search,
                construction_execution,
                outcome,
                ..
            } => {
                let mut children = construction_execution
                    .as_ref()
                    .map(default_construction_plan)
                    .into_iter()
                    .collect::<Vec<_>>();
                if let Some(search) = local_search {
                    let RuntimeLocalSearch::AcceptorForager {
                        selector: SelectorBinding::Omitted { policy, .. },
                        ..
                    } = search
                    else {
                        unreachable!("default search uses the omitted selector")
                    };
                    let mut declaration = defaults
                        .local_search_plan
                        .as_ref()
                        .expect("lowered default search")
                        .candidate_trace_plan();
                    add_eligibility(&mut declaration, omitted);
                    children.push(policy_plan(declaration, config, None, *policy));
                }
                CandidateTracePhasePlan::known(
                    "solverforge.runtime.default_runtime",
                    [
                        ("outcome", outcome.trace_label().to_string()),
                        ("phase_index", phase_index.to_string()),
                    ],
                    children,
                )
            }
        }
    }
}

/// The accepted-count horizon a lowered local-search phase runs with; a
/// descent phase has no forager and reports `none`.
fn accepted_count_limit<S, V, DM, IDM>(
    local_search: &RuntimeLocalSearch<S, V, DM, IDM>,
    config: &solverforge_config::LocalSearchConfig,
) -> String
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    match local_search {
        RuntimeLocalSearch::AcceptorForager { components, .. } => effective_accepted_count_limit(
            matches!(
                config.acceptor,
                Some(solverforge_config::AcceptorConfig::TabuSearch(_))
            ),
            config.forager.as_ref(),
            *components,
        ),
        RuntimeLocalSearch::VariableNeighborhoodDescent { .. } => "none".to_string(),
    }
}

/// Adds `key` to a plan node, keeping its attributes sorted and unique.
fn insert_attribute(plan: &mut CandidateTracePhasePlan, key: &str, value: String) {
    let position = plan
        .attributes
        .binary_search_by(|attribute| attribute.key.as_str().cmp(key))
        .expect_err("a resolved attribute is added once");
    plan.attributes.insert(
        position,
        CandidateTracePhaseAttribute {
            key: key.to_string(),
            value,
        },
    );
}
fn add_eligibility(plan: &mut CandidateTracePhasePlan, facts: &Eligibility) {
    let report = facts.report();
    if !report.is_empty() {
        insert_attribute(plan, "selector_eligibility", report);
    }
}

/// Keep the resolved choice distinct from its source: a solver-wide request
/// can skip an incompatible phase while still adapting a later one.
fn policy_plan(
    mut plan: CandidateTracePhasePlan,
    solver: &impl RuntimeConfig,
    requested: Option<SearchPolicy>,
    resolved: Option<SearchPolicy>,
) -> CandidateTracePhasePlan {
    let active = resolved == Some(SearchPolicy::Adaptive);
    let reason = match (requested, solver.root().search_policy) {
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

impl<S, V, DM, IDM, C: RuntimeConfig, H> CompiledRuntimePhaseRunner<S, V, DM, IDM, H, C>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<S, V, DM, IDM>,
{
    pub(super) fn final_phase_plan(&self) -> CandidateTracePhasePlan {
        let problem_change_passes = (self.problem_change_passes > 0).then(|| {
            (
                "problem_change_passes",
                self.problem_change_passes.to_string(),
            )
        });
        CandidateTracePhasePlan::known(
            "solverforge.runtime.compiled",
            std::iter::once(("phase_count", self.phases.len().to_string()))
                .chain(problem_change_passes),
            self.phases
                .iter()
                .zip(&self.prepared_phases)
                .map(|(phase, prepared)| {
                    phase.candidate_trace_plan(
                        &self.config,
                        prepared,
                        &self.mandatory_bindings,
                        &self.omitted_eligibility,
                    )
                })
                .collect(),
        )
    }
}
