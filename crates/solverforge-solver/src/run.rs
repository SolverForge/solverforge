//! Solver entry point.

use std::fmt;
use std::marker::PhantomData;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::time::Duration;

use solverforge_config::{SolverConfig, TerminationConfig};
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::{ParseableScore, Score};
use solverforge_scoring::{
    requires_weighted_mode, ConstraintSet, Director, ScoreDirector, UnweightedMode, WeightMode,
    WeightedMode,
};
use tracing::info;

use crate::builder::{RuntimeExtensionRegistry, Search};
use crate::constraint_weights::validate_constraint_weights;
use crate::manager::{SolverRuntime, SolverTerminalReason};
use crate::phase::Phase;
use crate::runtime::compiler::executor::{
    take_runtime_execution_failure, CompiledRuntimePhaseRunner,
};
use crate::runtime::compiler::{
    compile_runtime_graph, CompiledRuntimeExecutor, RuntimeGraphInput, RuntimeSource,
};
use crate::runtime_build_error::{RuntimeBuildError, RuntimeBuildResult};
use crate::scope::{ProgressCallback, SolverProgressKind, SolverProgressRef, SolverScope};
use crate::solver::Solver;
use crate::stats::{
    format_duration, whole_units_per_second, CandidateTraceExecutionPolicy,
    QualifiedCandidateTraceRunProvenance,
};
use crate::termination::{
    BestScoreTermination, StepCountTermination, Termination, TimeTermination,
    UnimprovedStepCountTermination, UnimprovedTimeTermination,
};

pub(crate) mod termination;
use termination::{build_solver_termination, ConfiguredSolverTermination};
pub(crate) use termination::{configured_best_score_limit, parse_configured_termination};

#[derive(Clone)]
pub(crate) struct ChannelProgressCallback<S: PlanningSolution> {
    runtime: SolverRuntime<S>,
    _phantom: PhantomData<fn() -> S>,
}

impl<S: PlanningSolution> ChannelProgressCallback<S> {
    fn new(runtime: SolverRuntime<S>) -> Self {
        Self {
            runtime,
            _phantom: PhantomData,
        }
    }
}

impl<S: PlanningSolution> fmt::Debug for ChannelProgressCallback<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelProgressCallback").finish()
    }
}

impl<S: PlanningSolution> ProgressCallback<S> for ChannelProgressCallback<S> {
    fn publishes_progress(&self) -> bool {
        self.runtime.is_retained()
    }

    fn invoke(&self, progress: SolverProgressRef<'_, S>) {
        match progress.kind {
            SolverProgressKind::Progress => {
                self.runtime.emit_progress(
                    progress.current_score.copied(),
                    progress.best_score.copied(),
                    progress.telemetry,
                );
            }
            SolverProgressKind::BestSolution => {
                if let (Some(solution), Some(score)) = (progress.solution, progress.best_score) {
                    self.runtime.emit_best_solution(
                        (*solution).clone(),
                        progress.current_score.copied(),
                        *score,
                        progress.telemetry,
                    );
                }
            }
        }
    }
}

/// Logs the `solve_start` tracing event with the entity count and exactly
/// one solve scale: `element_count` for list models or `candidate_count` for
/// scalar models.
///
/// # Panics
///
/// Panics unless exactly one of `element_count` and `candidate_count` is
/// `Some`.
pub fn log_solve_start(
    entity_count: usize,
    element_count: Option<usize>,
    candidate_count: Option<usize>,
) {
    match (element_count, candidate_count) {
        (Some(element_count), None) => {
            info!(
                event = "solve_start",
                entity_count = entity_count,
                element_count = element_count,
                solve_shape = "list",
            );
        }
        (None, Some(candidate_count)) => {
            info!(
                event = "solve_start",
                entity_count = entity_count,
                candidate_count = candidate_count,
                solve_shape = "scalar",
            );
        }
        _ => {
            panic!(
                "log_solve_start requires exactly one solve scale: list elements or scalar candidates"
            );
        }
    }
}

/// Runs one configured model through the immutable runtime graph compiler and
/// retained compiled runner.
///
/// `build_search` creates the one descriptor-resolved declaration consumed by
/// the compiled graph. Every model, including a zero-work model, follows this
/// one lifecycle; the public API never exposes a graph, prepared source
/// catalog, or phase-builder fallback.
///
/// `constraints` builds a constraint set for a given solution. It builds the
/// working solution's constraint set and every evaluator replica's, so parallel
/// local-search evaluation can fork replicas for any model.
///
/// Scores on the unweighted director: a solution type that carries runtime
/// constraint weights solves through
/// `try_run_weighted_solver_with_config_and_search`, and fails here when
/// some multiplier differs from `1`.
#[allow(clippy::too_many_arguments)]
pub fn try_run_solver_with_config_and_search<S, C, V, DM, IDM, Declaration, BuildSearch>(
    solution: S,
    constraints: fn(&S) -> C,
    descriptor: SolutionDescriptor,
    entity_count_by_descriptor: fn(&S, usize) -> usize,
    runtime: SolverRuntime<S>,
    config: SolverConfig,
    log_scale: fn(&S),
    qualified_candidate_trace_provenance: Option<QualifiedCandidateTraceRunProvenance>,
    build_search: BuildSearch,
) -> RuntimeBuildResult<S>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    C: ConstraintSet<S, S::Score>,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    IDM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    Declaration: Search<S, V, DM, IDM>,
    Declaration::Extensions: RuntimeExtensionRegistry<S, V, DM, IDM>,
    BuildSearch: FnOnce(&SolverConfig, SolutionDescriptor) -> RuntimeBuildResult<Declaration>,
{
    try_run_solver_with_config_and_search_request::<S, C, UnweightedMode, V, DM, IDM, _, _>(
        solution,
        constraints,
        descriptor,
        entity_count_by_descriptor,
        runtime,
        config,
        log_scale,
        qualified_candidate_trace_provenance,
        build_search,
        Delivery::Return,
    )
    .map(|solution| solution.expect("return delivery retains the solution"))
}

/// Generated manager jobs transfer their final solution to the runtime.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn try_publish_solver_with_config_and_search<S, C, M, V, DM, IDM, Declaration, BuildSearch>(
    solution: S,
    constraints: fn(&S) -> C,
    descriptor: SolutionDescriptor,
    entity_count_by_descriptor: fn(&S, usize) -> usize,
    runtime: SolverRuntime<S>,
    config: SolverConfig,
    log_scale: fn(&S),
    qualified_candidate_trace_provenance: Option<QualifiedCandidateTraceRunProvenance>,
    build_search: BuildSearch,
) -> RuntimeBuildResult<()>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    C: ConstraintSet<S, S::Score>,
    M: WeightMode,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    IDM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    Declaration: Search<S, V, DM, IDM>,
    Declaration::Extensions: RuntimeExtensionRegistry<S, V, DM, IDM>,
    BuildSearch: FnOnce(&SolverConfig, SolutionDescriptor) -> RuntimeBuildResult<Declaration>,
{
    try_run_solver_with_config_and_search_request::<S, C, M, V, DM, IDM, _, _>(
        solution,
        constraints,
        descriptor,
        entity_count_by_descriptor,
        runtime,
        config,
        log_scale,
        qualified_candidate_trace_provenance,
        build_search,
        Delivery::Publish,
    )
    .map(drop)
}

enum Delivery {
    Publish,
    Return,
}

#[allow(clippy::too_many_arguments)]
fn try_run_solver_with_config_and_search_request<S, C, M, V, DM, IDM, Declaration, BuildSearch>(
    solution: S,
    constraints: fn(&S) -> C,
    descriptor: SolutionDescriptor,
    entity_count_by_descriptor: fn(&S, usize) -> usize,
    runtime: SolverRuntime<S>,
    config: SolverConfig,
    log_scale: fn(&S),
    qualified_candidate_trace_provenance: Option<QualifiedCandidateTraceRunProvenance>,
    build_search: BuildSearch,
    delivery: Delivery,
) -> RuntimeBuildResult<Option<S>>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    C: ConstraintSet<S, S::Score>,
    M: WeightMode,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    IDM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    Declaration: Search<S, V, DM, IDM>,
    Declaration::Extensions: RuntimeExtensionRegistry<S, V, DM, IDM>,
    BuildSearch: FnOnce(&SolverConfig, SolutionDescriptor) -> RuntimeBuildResult<Declaration>,
{
    // Every configured run entry point arrives here, so a retained job's
    // override applies to generated, weighted and bridge solves alike.
    let config = runtime.apply_config_override(config);
    log_scale(&solution);
    let main_constraints = constraints(&solution);
    if let Err(error) = validate_constraint_weights(&solution, &main_constraints) {
        runtime.emit_failed(error.to_string());
        return Err(error);
    }
    if !M::WEIGHTED && requires_weighted_mode(&solution) {
        let error = RuntimeBuildError::ConstraintWeights {
            message: "this solution type carries constraint weights; solve it through \
                      `try_run_weighted_solver_with_config_and_search`"
                .to_string(),
        };
        runtime.emit_failed(error.to_string());
        return Err(error);
    }

    let declaration = match build_search(&config, descriptor) {
        Ok(declaration) => declaration,
        Err(error) => {
            runtime.emit_failed(error.to_string());
            return Err(error);
        }
    };
    let (context, extensions) = declaration.into_runtime_parts();
    // The declaration owns the descriptor for both scoring and child graph compilation.
    let input = RuntimeGraphInput::new(context, extensions);
    let (runner, settings) =
        match compile_runtime_runner(config, &input, weight_modes::SolveSettings::from_validated) {
            Ok(runner) => runner,
            Err(error) => {
                runtime.emit_failed(error.to_string());
                return Err(error);
            }
        };

    let result = match catch_unwind(AssertUnwindSafe(|| {
        weight_modes::solve_in_weight_modes::<S, C, M, _>(
            weight_modes::ModeSolve {
                solution,
                constraints: main_constraints,
                constraint_builder: constraints,
                descriptor: input.context().descriptor(),
                entity_count_by_descriptor,
                runtime,
                settings,
                qualified_candidate_trace_provenance,
            },
            runner,
        )
    })) {
        Ok(result) => result,
        Err(payload) => match take_runtime_execution_failure(payload) {
            Ok(error) => {
                runtime.emit_failed(error.to_string());
                return Err(error);
            }
            Err(payload) => resume_unwind(payload),
        },
    };

    let crate::solver::SolveResult {
        solution,
        current_score,
        best_score: final_score,
        terminal_reason,
        stats,
    } = result;
    let final_move_speed = whole_units_per_second(stats.moves_evaluated(), stats.elapsed());
    let acceptance_rate = stats.acceptance_rate();
    let (steps, score_calculations) = (stats.step_count(), stats.score_calculations());
    let generated = stats.generated_throughput();
    let evaluated = stats.evaluated_throughput();
    let accepted = stats.moves_accepted();
    let final_telemetry = if runtime.is_retained() {
        stats.into_snapshot()
    } else {
        Default::default()
    };
    let mut result = None;
    match terminal_reason {
        SolverTerminalReason::Completed | SolverTerminalReason::TerminatedByConfig => {
            let publication = match delivery {
                Delivery::Publish => std::borrow::Cow::Owned(solution),
                Delivery::Return => std::borrow::Cow::Borrowed(&*result.insert(solution)),
            };
            runtime.complete(
                publication,
                current_score,
                final_score,
                final_telemetry,
                terminal_reason,
            );
        }
        SolverTerminalReason::Cancelled => {
            result = Some(solution);
            runtime.emit_cancelled(current_score, Some(final_score), final_telemetry);
        }
        SolverTerminalReason::Failed => {
            let error = RuntimeBuildError::Execution {
                phase_index: 0,
                message: "configured solver reported a failed terminal state".to_string(),
            };
            runtime.emit_failed(error.to_string());
            return Err(error);
        }
    }

    info!(
        event = "solve_end",
        score = %final_score,
        feasible = final_score.is_feasible(),
        steps,
        moves_generated = generated.count,
        moves_evaluated = evaluated.count,
        moves_accepted = accepted,
        score_calculations,
        generation_time = %format_duration(generated.elapsed),
        evaluation_time = %format_duration(evaluated.elapsed),
        moves_speed = final_move_speed,
        acceptance_rate = format!("{:.1}%", acceptance_rate * 100.0),
    );
    Ok(result)
}

/// Compiles one search declaration into the retained phase runner a
/// configured solve executes. The selector benchmark builds its runners here
/// too, so it measures the cursors this exact compilation produces.
pub(crate) fn compile_runtime_runner<S, V, DM, IDM, H, Setup>(
    config: SolverConfig,
    input: H,
    setup: impl FnOnce(&SolverConfig) -> Setup,
) -> RuntimeBuildResult<(CompiledRuntimePhaseRunner<S, V, DM, IDM, H>, Setup)>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    IDM: crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter<S>
        + Clone
        + Send
        + Sync
        + fmt::Debug
        + 'static,
    H: RuntimeSource<S, V, DM, IDM>,
{
    let graph = compile_runtime_graph(config, input).map_err(|error| {
        let message = error.to_string();
        RuntimeBuildError::Compilation {
            path: error.path,
            message,
        }
    })?;
    let settings = setup(graph.config());
    CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph))
        .map(|runner| (runner, settings))
}

pub(crate) mod weight_modes;

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
