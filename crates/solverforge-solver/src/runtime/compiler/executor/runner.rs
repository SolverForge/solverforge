//! The one retained phase runner for a compiled runtime graph.
//!
//! It consumes only prepared graph nodes and lowered frozen selectors. In
//! particular, it never re-enters public selector builders, reconstructs a
//! construction model, or owns a second provider registry.

mod bench;
mod failure;
mod local_search;
mod lowering;
mod phase_plan;
mod problem_change;
#[cfg(test)]
mod test_access;

use std::fmt::{self, Debug};

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{ParseableScore, Score};
use solverforge_scoring::Director;

use crate::builder::CustomSearchPhase;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::Phase;
use crate::runtime::compiler::{
    RepairDeclarations, RuntimeConfig, RuntimeGraphInput, RuntimeSource,
};
use crate::runtime::finalize_noop_construction;
use crate::runtime_build_error::RuntimeBuildResult;
use crate::scope::{ProgressCallback, SolverScope};
use crate::stats::CandidateTracePhasePlan;

use super::completion::{publish_if_mandatory_complete, require_mandatory_completion};
use super::local_search::{ProviderExecutionState, RuntimeNeighborhoodState};
use super::partitioned::{solve_partitioned_instance, RuntimeExtensionInstance, SourceExtension};
use super::{
    CompiledRuntimeExecutor, ConstructionExecution, DefaultRuntimeConstructionExecution,
    PreparedConstruction, PreparedRuntimeExecution, PreparedRuntimePhase,
};
use crate::runtime::compiler::input::RunnerSource;
use crate::runtime::compiler::DefaultRuntimeBindings;
pub(crate) use failure::panic_runtime_execution_error;
use failure::{map_preparation_error, panic_execution_error};
use local_search::RuntimeLocalSearch;
use lowering::lower_runner_phase;

pub(crate) use bench::ScalarConstructionHandoff;
pub(crate) use failure::take_runtime_execution_failure;

type RetainedPhase<S, V, DM, IDM, H, K = solverforge_config::ConstructionHeuristicConfig> =
    PreparedRuntimePhase<PreparedConstruction<S, V, DM, IDM, K>, SourceExtension<S, V, DM, IDM, H>>;

/// One retained per-solve executor. A public configured entrypoint creates it
/// after graph compilation/preparation and hands it to the ordinary solver as
/// a single `Phase`; pause and resume happen inside that same object.
pub(crate) struct CompiledRuntimePhaseRunner<
    S,
    V,
    DM,
    IDM,
    H,
    C: RuntimeConfig = solverforge_config::SolverConfig,
> where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<S, V, DM, IDM>,
{
    source: RunnerSource<S, V, DM, IDM, H>,
    execution: PreparedRuntimeExecution<S, V, DM, IDM, SourceExtension<S, V, DM, IDM, H>>,
    prepared_phases: Vec<RetainedPhase<S, V, DM, IDM, H, C::Construction>>,
    phases: Vec<RunnerPhase<S, V, DM, IDM>>,
    // Configured phases with omitted selectors run serially against this one arena.
    omitted_selector: Option<RuntimeNeighborhoodState<S, V, DM, IDM>>,
    config: C,
    provider_state: ProviderExecutionState,
    mandatory_bindings: DefaultRuntimeBindings<S, V, DM, IDM>,
    mandatory_completion_published: bool,
    terminal_notified: bool,
    problem_change_passes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunnerPhaseOutcome {
    Pending,
    Executed,
    SkippedNoWork,
    SkippedTerminated,
}

impl RunnerPhaseOutcome {
    fn trace_label(self) -> &'static str {
        match self {
            Self::Pending => "not_reached_solver_termination",
            Self::Executed => "executed",
            Self::SkippedNoWork => "skipped_no_work",
            Self::SkippedTerminated => "skipped_terminated",
        }
    }

    fn from_construction(execution: ConstructionExecution) -> Self {
        match execution.outcome {
            super::ResolvedConstructionExecutionOutcome::Executed => Self::Executed,
            super::ResolvedConstructionExecutionOutcome::SkippedNoWork => Self::SkippedNoWork,
            super::ResolvedConstructionExecutionOutcome::SkippedTerminated => {
                Self::SkippedTerminated
            }
        }
    }
}

enum RunnerPhase<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    Construction {
        phase_index: usize,
        declaration: Option<CandidateTracePhasePlan>,
        outcome: RunnerPhaseOutcome,
    },
    LocalSearch {
        phase_index: usize,
        declaration: Option<CandidateTracePhasePlan>,
        local_search: RuntimeLocalSearch<S, V, DM, IDM>,
        outcome: RunnerPhaseOutcome,
    },
    Extension {
        phase_index: usize,
        declaration: Option<CandidateTracePhasePlan>,
        outcome: RunnerPhaseOutcome,
    },
    DefaultRuntime {
        phase_index: usize,
        local_search: Option<RuntimeLocalSearch<S, V, DM, IDM>>,
        local_search_declaration: Option<CandidateTracePhasePlan>,
        construction_execution: Option<DefaultRuntimeConstructionExecution>,
        outcome: RunnerPhaseOutcome,
    },
}

impl<S, V, DM, IDM, C: RuntimeConfig, H> CompiledRuntimePhaseRunner<S, V, DM, IDM, H, C>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<S, V, DM, IDM>,
    RuntimeGraphInput<S, V, DM, IDM, H::Extensions>: Sync,
{
    /// Instantiates extensions in frozen configuration order, lowers every
    /// frozen local-search node once, and creates the one solve-owned provider
    /// resource set. It does not bind a list source or invoke a provider.
    pub(crate) fn try_new(
        executor: CompiledRuntimeExecutor<S, V, DM, IDM, H, C>,
    ) -> RuntimeBuildResult<Self> {
        let mut execution = executor.instantiate().map_err(map_preparation_error)?;
        assert_eq!(
            execution.phases.len(),
            executor.graph().phases().len(),
            "prepared runtime phases must retain the frozen graph order"
        );
        let mut graph = executor.into_graph();
        let solver_config = &mut graph.config;
        let mut mandatory_bindings = graph.default_bindings;
        let mut first_omitted = None;
        let mut prepared_phases = Vec::with_capacity(graph.phases.len());
        let mut phases = Vec::with_capacity(graph.phases.len());
        for (phase_index, (registration, declared)) in std::mem::take(&mut execution.phases)
            .into_iter()
            .zip(graph.phases)
            .enumerate()
        {
            let (prepared, phase) = lower_runner_phase(
                phase_index,
                registration,
                declared,
                solver_config,
                &mandatory_bindings,
                &mut first_omitted,
            )?;
            prepared_phases.push(prepared);
            phases.push(phase);
        }
        let omitted_selector = first_omitted
            .map(|index| {
                lowering::lower_omitted_selector(&mut mandatory_bindings, solver_config, index)
            })
            .transpose()?;
        let needs_input = prepared_phases.iter().any(|phase| {
            matches!(
                phase,
                PreparedRuntimePhase::Extension(RuntimeExtensionInstance::Partitioned(_))
            )
        });
        Ok(Self {
            source: RunnerSource::new(graph.source, needs_input),
            execution,
            prepared_phases,
            phases,
            omitted_selector,
            config: graph.config,
            provider_state: ProviderExecutionState::default(),
            mandatory_bindings,
            mandatory_completion_published: false,
            terminal_notified: false,
            problem_change_passes: 0,
        })
    }

    fn solve_phase<D, ProgressCb>(
        &mut self,
        index: usize,
        solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
    ) where
        D: Director<S>,
        ProgressCb: ProgressCallback<S>,
    {
        let phase_index = self.phases[index].phase_index();
        let Self {
            source,
            execution,
            prepared_phases,
            phases,
            provider_state,
            mandatory_bindings,
            mandatory_completion_published,
            ..
        } = self;
        let (prepared, runner_phase) = (&mut prepared_phases[index], &mut phases[index]);
        let declarations = |config| RepairDeclarations {
            config,
            defaults: mandatory_bindings.local_search_plan.as_ref(),
        };
        match (prepared, runner_phase) {
            (
                PreparedRuntimePhase::Construction(construction),
                RunnerPhase::Construction { outcome, .. },
            ) => {
                let construction_execution = super::execute_prepared_construction(
                    execution,
                    construction,
                    mandatory_bindings,
                    source.providers(),
                    false,
                    None,
                    solver_scope,
                )
                .unwrap_or_else(|error| panic_execution_error(error));
                if !construction_execution.ran() {
                    finalize_noop_construction(solver_scope);
                }
                *outcome = RunnerPhaseOutcome::from_construction(construction_execution);
                publish_if_mandatory_complete(
                    execution,
                    mandatory_bindings,
                    source.providers(),
                    mandatory_completion_published,
                    phase_index,
                    solver_scope,
                )
                .unwrap_or_else(|error| panic_runtime_execution_error(error));
            }
            (
                PreparedRuntimePhase::LocalSearch(_),
                RunnerPhase::LocalSearch {
                    local_search,
                    outcome,
                    ..
                },
            ) => {
                if require_mandatory_completion(
                    execution,
                    mandatory_bindings,
                    source.providers(),
                    mandatory_completion_published,
                    phase_index,
                    solver_scope,
                )
                .unwrap_or_else(|error| panic_runtime_execution_error(error))
                {
                    let config = Some(self.config.local_search(phase_index));
                    local_search.solve(
                        &self.config.root().move_thread_count,
                        config,
                        &mut self.omitted_selector,
                        &mut provider_state.bind(source.providers(), declarations(config)),
                        solver_scope,
                    );
                    *outcome = RunnerPhaseOutcome::Executed;
                } else {
                    *outcome = RunnerPhaseOutcome::SkippedTerminated;
                }
            }
            (
                PreparedRuntimePhase::Extension(extension),
                RunnerPhase::Extension { outcome, .. },
            ) => {
                match extension {
                    RuntimeExtensionInstance::Custom(phase) => phase.solve(solver_scope),
                    RuntimeExtensionInstance::Partitioned(instance) => {
                        let RunnerSource::Declaration(source) = source else {
                            unreachable!("a runner with a partitioned phase keeps its declaration");
                        };
                        solve_partitioned_instance(
                            instance,
                            &self.config,
                            phase_index,
                            source.input(),
                            solver_scope,
                        );
                    }
                }
                *outcome = RunnerPhaseOutcome::Executed;
                publish_if_mandatory_complete(
                    execution,
                    mandatory_bindings,
                    source.providers(),
                    mandatory_completion_published,
                    phase_index,
                    solver_scope,
                )
                .unwrap_or_else(|error| panic_runtime_execution_error(error));
            }
            (
                PreparedRuntimePhase::DefaultRuntime(default),
                RunnerPhase::DefaultRuntime {
                    local_search,
                    construction_execution,
                    outcome,
                    ..
                },
            ) => {
                let record = super::execute_prepared_default_construction(
                    execution,
                    default,
                    mandatory_bindings,
                    source.providers(),
                    solver_scope,
                )
                .unwrap_or_else(|error| panic_execution_error(error));
                let construction_outcome = record.outcome();
                if !record.ran_child_phase {
                    finalize_noop_construction(solver_scope);
                }
                *construction_execution = Some(record);
                let mandatory_complete = require_mandatory_completion(
                    execution,
                    mandatory_bindings,
                    source.providers(),
                    mandatory_completion_published,
                    phase_index,
                    solver_scope,
                )
                .unwrap_or_else(|error| panic_runtime_execution_error(error));
                let local_search_ran = if mandatory_complete && !solver_scope.should_terminate() {
                    if let Some(local_search) = local_search {
                        local_search.solve(
                            &self.config.root().move_thread_count,
                            None,
                            &mut self.omitted_selector,
                            &mut provider_state.bind(source.providers(), declarations(None)),
                            solver_scope,
                        );
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                *outcome = if local_search_ran {
                    RunnerPhaseOutcome::Executed
                } else {
                    RunnerPhaseOutcome::from_construction(ConstructionExecution {
                        outcome: construction_outcome,
                    })
                };
            }
            _ => panic!("prepared runtime phase must retain its lowered runner variant"),
        }
    }

    fn final_phase_plan(&mut self) -> CandidateTracePhasePlan {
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
                .iter_mut()
                .map(|phase| phase.take_candidate_trace_plan(&self.config))
                .collect(),
        )
    }
}

impl<S, V, DM, IDM, C: RuntimeConfig, H> Debug for CompiledRuntimePhaseRunner<S, V, DM, IDM, H, C>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<S, V, DM, IDM>,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledRuntimePhaseRunner")
            .field("phase_count", &self.phases.len())
            .finish()
    }
}

impl<S, V, DM, IDM, C: RuntimeConfig, H, D, ProgressCb> Phase<S, D, ProgressCb>
    for CompiledRuntimePhaseRunner<S, V, DM, IDM, H, C>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    H: RuntimeSource<S, V, DM, IDM> + Send,
    H::Providers: Send,
    RuntimeGraphInput<S, V, DM, IDM, H::Extensions>: Sync,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    fn solve(&mut self, solver_scope: &mut SolverScope<'_, S, D, ProgressCb>) {
        self.solve_passes(solver_scope);
    }

    fn phase_type_name(&self) -> &'static str {
        "CompiledRuntime"
    }

    fn defers_initial_best_solution_publication(&self) -> bool {
        !self.mandatory_bindings.list_slots.is_empty()
            || self.mandatory_bindings.scalar_slots.iter().any(|binding| {
                !binding.assignment_owned
                    && !binding
                        .slot
                        .bind(self.source.providers())
                        .allows_unassigned()
            })
            || !self.mandatory_bindings.assignment_groups.is_empty()
    }

    fn on_solver_terminal(&mut self, solver_scope: &mut SolverScope<'_, S, D, ProgressCb>) {
        if self.terminal_notified {
            return;
        }
        self.terminal_notified = true;
        solver_scope.close_problem_changes();
        for (prepared, runner_phase) in self.prepared_phases.iter_mut().zip(&mut self.phases) {
            if let (
                PreparedRuntimePhase::Extension(RuntimeExtensionInstance::Custom(phase)),
                RunnerPhase::Extension { .. },
            ) = (prepared, runner_phase)
            {
                phase.on_solver_terminal(solver_scope);
            }
        }
        solver_scope.finalize_resolved_phase_plan(self.final_phase_plan());
        let phase_index = self
            .phases
            .last()
            .map(RunnerPhase::phase_index)
            .unwrap_or(0);
        require_mandatory_completion(
            &mut self.execution,
            &self.mandatory_bindings,
            self.source.providers(),
            &mut self.mandatory_completion_published,
            phase_index,
            solver_scope,
        )
        .unwrap_or_else(|error| panic_runtime_execution_error(error));
    }

    fn candidate_trace_plan(&self) -> CandidateTracePhasePlan {
        // Default construction resolves against the post-predecessor working
        // state, so no pre-solve plan can honestly claim its child sequence.
        // The terminal hook replaces this provisional marker exactly once.
        CandidateTracePhasePlan::opaque("solverforge.runtime.compiled.pending_resolution")
    }
}
