//! The configured runtime's `partitioned_search` phase: the registered
//! partitioner splits the working solution, each partition is solved by a
//! runner compiled from the phase's child configuration, and the solved
//! partitions are merged back.

use std::fmt::Debug;

use solverforge_config::{AcceptorConfig, PhaseConfig, SearchPolicy};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{ParseableScore, Score};
use solverforge_scoring::Director;

use crate::builder::RuntimeExtensionRegistry;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::partitioned::config::PartitionedSearchConfig;
use crate::phase::partitioned::execution::solve_partitioned;
use crate::phase::Phase;
use crate::runtime::compiler::graph::{
    CompiledRuntimeExtension, CompiledRuntimeGraph, Eligibility,
};
use crate::runtime::compiler::{
    compile::compile_subgraph, partition_child_config, CompiledAcceptorForagerSelector,
    CompiledLocalSearch, CompiledRuntimePhase, DefaultLocalSearchEligibility,
    DefaultRuntimeBindings, RuntimeConfig, RuntimeGraphInput, RuntimeSource,
};
use crate::runtime_build_error::RuntimeBuildError;
use crate::scope::{ProgressCallback, SolverScope};
use crate::stats::CandidateTracePhasePlan;

use super::runner::panic_runtime_execution_error;
use super::trace::{
    add_eligibility, effective_accepted_count_limit, extension_plan, insert_attribute,
    local_search_config_plan, partitioned_extension_plan, policy_plan,
};
use super::{CompiledRuntimeExecutor, CompiledRuntimePhaseRunner};

#[cfg(test)]
mod tests;

/// One instantiated extension phase of a compiled runner.
pub(crate) enum RuntimeExtensionInstance<Phase, Partitioner> {
    /// A registered custom phase.
    Custom(Phase),
    /// A `partitioned_search` phase with its registered partitioner.
    Partitioned(PartitionedInstance<Partitioner>),
}

/// The extension instance type of a runner over source `H`.
pub(crate) type SourceExtension<S, V, DM, IDM, H> =
    RuntimeExtensionInstance<
        <<H as RuntimeSource<S, V, DM, IDM>>::Extensions as RuntimeExtensionRegistry<
            S,
            V,
            DM,
            IDM,
        >>::Phase,
        <<H as RuntimeSource<S, V, DM, IDM>>::Extensions as RuntimeExtensionRegistry<
            S,
            V,
            DM,
            IDM,
        >>::Partitioner,
    >;

/// A `partitioned_search` phase instantiated for one solve.
pub(crate) struct PartitionedInstance<Partitioner> {
    partitioner: Partitioner,
    config: PartitionedSearchConfig,
}

impl<Partitioner> PartitionedInstance<Partitioner> {
    pub(crate) fn new(
        partitioner: Partitioner,
        config: &solverforge_config::PartitionedSearchConfig,
    ) -> Self {
        Self {
            partitioner,
            config: PartitionedSearchConfig::from_serialized(config),
        }
    }
}

impl<Partitioner: Debug> Debug for PartitionedInstance<Partitioner> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PartitionedInstance")
            .field("partitioner", &self.partitioner)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Runs one partitioned phase. Each partition gets a director forked from
/// the solve's own director over the partition and a runner compiled from
/// the child configuration over the parent's declaration; the compilation
/// cannot fail here because the graph compiler already compiled the same
/// child configuration.
pub(super) fn solve_partitioned_instance<S, V, DM, IDM, E, D, ProgressCb>(
    instance: &PartitionedInstance<E::Partitioner>,
    parent: &impl RuntimeConfig,
    index: usize,
    input: &RuntimeGraphInput<S, V, DM, IDM, E>,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
    RuntimeGraphInput<S, V, DM, IDM, E>: Sync,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let PhaseConfig::PartitionedSearch(phase) = &parent.phases()[index] else {
        unreachable!("partition must retain its configured phase index")
    };
    let child = partition_child_config(parent, phase);
    let solve_children = |child_scope: &mut SolverScope<'_, S, D>| {
        let graph = compile_subgraph(&child, input, &mut false).unwrap_or_else(|error| {
            let message = error.to_string();
            panic_runtime_execution_error(RuntimeBuildError::Compilation {
                path: error.path,
                message,
            })
        });
        let mut runner = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph))
            .unwrap_or_else(|error| panic_runtime_execution_error(error));
        Phase::solve(&mut runner, child_scope);
        #[cfg(test)]
        if let Some(observe) = input.observe_partition {
            observe(runner.partition_for_test());
        }
    };
    solve_partitioned(
        solver_scope,
        &instance.partitioner,
        &instance.config,
        phase.termination.as_ref(),
        |director: &D, partition| {
            director.fork_for_solution(partition).expect(
                "partitioned search requires a director built with a constraint-set constructor",
            )
        },
        &solve_children,
    );
}

/// The child declarations compilation validated for one partitioned phase,
/// moved out of that graph and rendered only when the plan is published.
/// Every partition compiles the same configuration, so this one copy
/// describes them all; it holds nothing a partition did.
pub(crate) struct PartitionPhases<S, V, DM, IDM> {
    phase_index: usize,
    phases: Vec<CompiledRuntimePhase<S, V, DM, IDM>>,
    bindings: DefaultRuntimeBindings<S, V, DM, IDM>,
    /// Whether omitted child phases include the default local search.
    default_search: bool,
    nested: Vec<Self>,
}

impl<S, V, DM, IDM> PartitionPhases<S, V, DM, IDM>
where
    S: PlanningSolution,
{
    /// Keeps the compiled children of the partitioned phase at `phase_index`;
    /// `nested` holds those of the partitioned phases among them.
    pub(crate) fn retain<H, C: RuntimeConfig>(
        phase_index: usize,
        graph: CompiledRuntimeGraph<S, V, DM, IDM, H, C>,
        nested: Vec<Self>,
    ) -> Self
    where
        S::Score: ParseableScore,
    {
        let bindings = graph.default_bindings;
        let default_search = graph.config.phases().is_empty()
            && bindings.local_search_plan.is_some()
            && bindings
                .local_search_policy
                .eligibility::<S>(graph.config.termination())
                == DefaultLocalSearchEligibility::Eligible;
        Self {
            phase_index,
            phases: graph.phases,
            bindings,
            default_search,
            nested,
        }
    }

    fn phase_plan(
        &self,
        config: &impl RuntimeConfig,
        index: usize,
        phase: &CompiledRuntimePhase<S, V, DM, IDM>,
    ) -> CandidateTracePhasePlan {
        let children = match phase {
            CompiledRuntimePhase::Construction(_) => {
                let PhaseConfig::ConstructionHeuristic(construction) = &config.phases()[index]
                else {
                    unreachable!("construction must retain its configured phase index")
                };
                vec![CandidateTracePhasePlan::known(
                    "solverforge.runtime.partition.construction",
                    [("config", format!("{construction:?}"))],
                    Vec::new(),
                )]
            }
            CompiledRuntimePhase::LocalSearch(search) => {
                vec![self.local_search_plan(config, index, search)]
            }
            CompiledRuntimePhase::Extension(CompiledRuntimeExtension::Custom) => {
                vec![extension_plan("custom")]
            }
            CompiledRuntimePhase::Extension(CompiledRuntimeExtension::Partitioned) => {
                vec![partitioned_plan(config, index, &self.nested)]
            }
            CompiledRuntimePhase::DefaultRuntime => self.default_plans(config),
        };
        // No outcome: each partition reaches its own.
        CandidateTracePhasePlan::known(
            "solverforge.runtime.partition.phase",
            [("phase_index", index.to_string())],
            children,
        )
    }

    fn local_search_plan(
        &self,
        config: &impl RuntimeConfig,
        index: usize,
        search: &CompiledLocalSearch<S, V, DM, IDM>,
    ) -> CandidateTracePhasePlan {
        let local = config.local_search(index);
        let components = self.bindings.local_search_components;
        let (resolved, facts, omitted, limit) = match search {
            CompiledLocalSearch::AcceptorForager {
                resolved_policy,
                selector,
            } => {
                let (facts, omitted) = match selector {
                    CompiledAcceptorForagerSelector::Explicit(selector) => {
                        (selector.eligibility_facts(), None)
                    }
                    CompiledAcceptorForagerSelector::OmittedDefault => (
                        self.bindings.default_eligibility_facts(),
                        self.bindings.local_search_plan.as_ref(),
                    ),
                };
                let limit = effective_accepted_count_limit(
                    matches!(local.acceptor, Some(AcceptorConfig::TabuSearch(_))),
                    local.forager.as_ref(),
                    components,
                );
                (*resolved_policy, facts, omitted, limit)
            }
            CompiledLocalSearch::VariableNeighborhoodDescent { .. } => (
                local.search_policy,
                Eligibility::default(),
                None,
                "none".to_string(),
            ),
        };
        let mut plan = local_search_config_plan(local, resolved, components, omitted);
        add_eligibility(&mut plan, &facts);
        let mut plan = policy_plan(plan, config, local.search_policy, resolved);
        insert_attribute(&mut plan, "forager_accepted_count_limit", limit);
        plan
    }

    /// Default construction resolves against each partition's own state, so
    /// its stages are unknown here; the default local search is not.
    fn default_plans(&self, config: &impl RuntimeConfig) -> Vec<CandidateTracePhasePlan> {
        let mut plans = vec![CandidateTracePhasePlan::opaque(
            "solverforge.runtime.default_construction",
        )];
        if let (true, Some(search)) = (self.default_search, &self.bindings.local_search_plan) {
            let resolved = config.root().search_policy.filter(|policy| {
                *policy != SearchPolicy::Adaptive || self.bindings.default_eligible()
            });
            let mut plan = search.candidate_trace_plan();
            add_eligibility(&mut plan, &self.bindings.default_eligibility_facts());
            plans.push(policy_plan(plan, config, None, resolved));
        }
        plans
    }
}

/// The plan node of the partitioned phase at `phase_index` of `parent`, with
/// one child per configured child phase rather than one per partition.
pub(super) fn partitioned_plan<S, V, DM, IDM>(
    parent: &impl RuntimeConfig,
    phase_index: usize,
    partitions: &[PartitionPhases<S, V, DM, IDM>],
) -> CandidateTracePhasePlan
where
    S: PlanningSolution,
{
    let PhaseConfig::PartitionedSearch(phase) = &parent.phases()[phase_index] else {
        unreachable!("partition must retain its configured phase index")
    };
    let retained = partitions
        .iter()
        .find(|partition| partition.phase_index == phase_index)
        .expect("compilation retains every partitioned phase's children");
    let child = partition_child_config(parent, phase);
    partitioned_extension_plan(
        retained
            .phases
            .iter()
            .enumerate()
            .map(|(index, phase)| retained.phase_plan(&&child, index, phase))
            .collect(),
    )
}
