#[path = "run_tests/detached.rs"]
mod detached;

use super::{build_solver_termination, log_solve_start, try_run_solver_with_config_and_search};
use crate::builder::{RuntimeModel, SearchContext};
use crate::manager::{SolverRuntime, SolverTerminalReason};
use crate::phase::Phase;
use crate::scope::{ProgressCallback, SolverScope};
use crate::solver::Solver;
use crate::stats::{
    CandidateTraceExternalDigest, CandidateTraceQualificationStatus,
    QualifiedCandidateTraceRunProvenance,
};
use crate::DefaultCrossEntityDistanceMeter;
use solverforge_config::{CandidateTraceConfig, SolverConfig};
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_core::ConstraintRef;
use solverforge_scoring::{
    ConstraintAnalysis, ConstraintMetadata, ConstraintResult, ConstraintSet, ScoreDirector,
};
use std::any::TypeId;
use std::num::NonZeroUsize;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

#[derive(Clone)]
struct TestSolution {
    score: Option<SoftScore>,
}

impl PlanningSolution for TestSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[derive(Debug)]
struct ScoreFromSolutionConstraints;

impl ConstraintSet<TestSolution, SoftScore> for ScoreFromSolutionConstraints {
    fn evaluate_all(&self, solution: &TestSolution) -> SoftScore {
        solution.score.unwrap_or(SoftScore::ZERO)
    }

    fn constraint_count(&self) -> usize {
        0
    }

    fn constraint_metadata_entries(&self) -> Vec<ConstraintMetadata<'_>> {
        Vec::new()
    }

    fn evaluate_each<'a>(
        &'a self,
        _solution: &TestSolution,
    ) -> Vec<ConstraintResult<'a, SoftScore>> {
        Vec::new()
    }

    fn evaluate_detailed<'a>(
        &'a self,
        _solution: &TestSolution,
    ) -> Vec<ConstraintAnalysis<'a, SoftScore>> {
        Vec::new()
    }

    fn initialize_all(&mut self, solution: &TestSolution) -> SoftScore {
        self.evaluate_all(solution)
    }

    fn on_insert_all(
        &mut self,
        solution: &TestSolution,
        _entity_index: usize,
        _descriptor_index: usize,
    ) -> SoftScore {
        self.evaluate_all(solution)
    }

    fn on_retract_all(
        &mut self,
        solution: &TestSolution,
        _entity_index: usize,
        _descriptor_index: usize,
    ) -> SoftScore {
        -self.evaluate_all(solution)
    }

    fn reset_all(&mut self) {}

    fn constraint_weight_refs<'a>(&'a self, _refs: &mut Vec<&'a ConstraintRef>) {}

    fn evaluate_all_weighted(&self, solution: &TestSolution, _multipliers: &[u32]) -> SoftScore {
        self.evaluate_all(solution)
    }

    fn evaluate_each_weighted<'a>(
        &'a self,
        solution: &TestSolution,
        _multipliers: &[u32],
    ) -> Vec<ConstraintResult<'a, SoftScore>> {
        self.evaluate_each(solution)
    }

    fn evaluate_detailed_weighted<'a>(
        &'a self,
        solution: &TestSolution,
        _multipliers: &[u32],
    ) -> Vec<ConstraintAnalysis<'a, SoftScore>> {
        self.evaluate_detailed(solution)
    }

    fn initialize_all_weighted(
        &mut self,
        solution: &TestSolution,
        _multipliers: &[u32],
    ) -> SoftScore {
        self.initialize_all(solution)
    }

    fn on_insert_all_weighted(
        &mut self,
        solution: &TestSolution,
        entity_index: usize,
        descriptor_index: usize,
        _multipliers: &[u32],
    ) -> SoftScore {
        self.on_insert_all(solution, entity_index, descriptor_index)
    }

    fn on_retract_all_weighted(
        &mut self,
        solution: &TestSolution,
        entity_index: usize,
        descriptor_index: usize,
        _multipliers: &[u32],
    ) -> SoftScore {
        self.on_retract_all(solution, entity_index, descriptor_index)
    }
}

#[derive(Debug)]
struct IncrementScorePhase {
    max_score: i64,
}

impl<ProgressCb>
    Phase<TestSolution, ScoreDirector<TestSolution, ScoreFromSolutionConstraints>, ProgressCb>
    for IncrementScorePhase
where
    ProgressCb: ProgressCallback<TestSolution>,
{
    fn solve(
        &mut self,
        solver_scope: &mut SolverScope<
            TestSolution,
            ScoreDirector<TestSolution, ScoreFromSolutionConstraints>,
            ProgressCb,
        >,
    ) {
        for next_score in 1..=self.max_score {
            if solver_scope.should_terminate() {
                break;
            }
            solver_scope.mutate(|score_director| {
                score_director.before_variable_changed(0, 0);
                score_director.working_solution_mut().score = Some(SoftScore::of(next_score));
                score_director.after_variable_changed(0, 0);
            });
            solver_scope.increment_step_count();
            solver_scope.calculate_score();
            solver_scope.update_best_solution();
        }
    }

    fn phase_type_name(&self) -> &'static str {
        "IncrementScore"
    }
}

fn test_descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("TestSolution", TypeId::of::<TestSolution>())
}

fn test_entity_count(_solution: &TestSolution, _descriptor_index: usize) -> usize {
    0
}

fn noop_log_scale(_solution: &TestSolution) {}

fn test_constraints(_solution: &TestSolution) -> ScoreFromSolutionConstraints {
    ScoreFromSolutionConstraints
}

#[test]
fn zero_variable_run_builds_the_normal_graph_and_search_declaration() {
    run_zero_variable_solver();
}

fn run_zero_variable_solver() {
    let declarations = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&declarations);
    let mut descriptor = test_descriptor();
    descriptor.entity_descriptors.reserve(1);
    let original = descriptor.entity_descriptors.as_ptr();
    let result = try_run_solver_with_config_and_search(
        TestSolution { score: None },
        test_constraints,
        descriptor,
        test_entity_count,
        SolverRuntime::detached(),
        SolverConfig::default(),
        noop_log_scale,
        None,
        move |config, descriptor| {
            assert_eq!(descriptor.entity_descriptors.as_ptr(), original);
            observed.fetch_add(1, Ordering::SeqCst);
            let model = RuntimeModel::<
                TestSolution,
                usize,
                DefaultCrossEntityDistanceMeter,
                DefaultCrossEntityDistanceMeter,
            >::new(Vec::new());
            Ok(SearchContext::new(descriptor, model, config.resolved_random_seed())?.defaults())
        },
    );

    result.unwrap_or_else(|error| panic!("zero-variable compiled run failed: {error}"));
    assert_eq!(declarations.load(Ordering::SeqCst), 1);
}

fn termination_config(termination: solverforge_config::TerminationConfig) -> SolverConfig {
    SolverConfig {
        termination: Some(termination),
        ..SolverConfig::default()
    }
}

#[test]
fn build_termination_preserves_missing_time_limit_as_unlimited() {
    let (termination, time_limit, policy) =
        build_solver_termination::<TestSolution>(&SolverConfig::default());
    assert!(policy.is_none());

    assert!(termination.is_unbounded());
    assert_eq!(time_limit, None);
}

#[test]
fn build_termination_treats_an_empty_config_as_unlimited() {
    let (termination, time_limit, _) = build_solver_termination::<TestSolution>(
        &termination_config(solverforge_config::TerminationConfig::default()),
    );

    assert!(termination.is_unbounded());
    assert_eq!(time_limit, None);
}

#[test]
fn work_criteria_install_no_time_limit_of_their_own() {
    for termination in [
        solverforge_config::TerminationConfig {
            best_score_limit: Some("0".to_string()),
            ..Default::default()
        },
        solverforge_config::TerminationConfig {
            step_count_limit: Some(10),
            ..Default::default()
        },
        solverforge_config::TerminationConfig {
            unimproved_step_count_limit: Some(10),
            ..Default::default()
        },
        solverforge_config::TerminationConfig {
            unimproved_seconds_spent_limit: Some(10),
            ..Default::default()
        },
    ] {
        let (termination, time_limit, _) =
            build_solver_termination::<TestSolution>(&termination_config(termination));
        assert!(!termination.is_unbounded());
        assert_eq!(time_limit, None);
    }
}

#[test]
fn build_termination_keeps_the_configured_time_limit() {
    let (_, time_limit, _) = build_solver_termination::<TestSolution>(&termination_config(
        solverforge_config::TerminationConfig {
            step_count_limit: Some(10),
            seconds_spent_limit: Some(5),
            ..Default::default()
        },
    ));

    assert_eq!(time_limit, Some(Duration::from_secs(5)));
}

#[test]
fn config_best_score_limit_stops_active_phase_loop() {
    let config = SolverConfig {
        termination: Some(solverforge_config::TerminationConfig {
            best_score_limit: Some("2".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (termination, time_limit, _) = build_solver_termination::<TestSolution>(&config);
    let descriptor = SolutionDescriptor::new("TestSolution", TypeId::of::<TestSolution>());
    let director = ScoreDirector::with_descriptor(
        TestSolution {
            score: Some(SoftScore::of(0)),
        },
        ScoreFromSolutionConstraints,
        descriptor,
        |_, _| 1,
    );

    let mut solver =
        Solver::new(IncrementScorePhase { max_score: 5 }).with_termination(termination);
    if let Some(time_limit) = time_limit {
        solver = solver.with_time_limit(time_limit);
    }

    let result = solver.solve(director, Some(&config));

    assert_eq!(
        result.terminal_reason,
        SolverTerminalReason::TerminatedByConfig
    );
    assert_eq!(result.best_score, SoftScore::of(2));
    assert_eq!(result.stats.step_count(), 2);
}

#[test]
fn every_configured_criterion_applies() {
    // The step limit (3) comes before the best-score limit (5), which used to
    // take precedence and hide it.
    let config = termination_config(solverforge_config::TerminationConfig {
        best_score_limit: Some("5".to_string()),
        step_count_limit: Some(3),
        ..Default::default()
    });
    let (termination, _, _) = build_solver_termination::<TestSolution>(&config);
    let descriptor = SolutionDescriptor::new("TestSolution", TypeId::of::<TestSolution>());
    let director = ScoreDirector::with_descriptor(
        TestSolution {
            score: Some(SoftScore::of(0)),
        },
        ScoreFromSolutionConstraints,
        descriptor,
        |_, _| 1,
    );

    let result = Solver::new(IncrementScorePhase { max_score: 10 })
        .with_termination(termination)
        .solve(director, Some(&config));

    assert_eq!(
        result.terminal_reason,
        SolverTerminalReason::TerminatedByConfig
    );
    assert_eq!(result.stats.step_count(), 3);
    assert_eq!(result.best_score, SoftScore::of(3));
}

#[test]
fn log_solve_start_rejects_missing_scale() {
    let panic = std::panic::catch_unwind(|| log_solve_start(4, None, None))
        .expect_err("missing solve scale must panic");
    let message = if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        panic!("unexpected panic payload");
    };
    assert!(message.contains("requires exactly one solve scale"));
}

#[test]
fn log_solve_start_rejects_ambiguous_scale() {
    let panic = std::panic::catch_unwind(|| log_solve_start(4, Some(3), Some(9)))
        .expect_err("ambiguous solve scale must panic");
    let message = if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        panic!("unexpected panic payload");
    };
    assert!(message.contains("requires exactly one solve scale"));
}

#[test]
fn qualified_solver_trace_preserves_exact_attestation_without_upgrading_normal_trace() {
    let config = SolverConfig {
        candidate_trace: Some(CandidateTraceConfig::new(
            NonZeroUsize::new(1).expect("one is non-zero"),
        )),
        ..SolverConfig::default()
    };
    let descriptor = SolutionDescriptor::new("TestSolution", TypeId::of::<TestSolution>());
    let director = ScoreDirector::with_descriptor(
        TestSolution {
            score: Some(SoftScore::ZERO),
        },
        ScoreFromSolutionConstraints,
        descriptor,
        |_, _| 1,
    );
    assert!(build_solver_termination::<TestSolution>(&config)
        .2
        .is_some());
    let digest = |byte| CandidateTraceExternalDigest::sha256([byte; 32]);
    let qualified = QualifiedCandidateTraceRunProvenance::externally_attested(
        digest(1),
        digest(2),
        digest(3),
        digest(4),
        digest(5),
        "solverforge-bench",
    )
    .expect("complete externally supplied run provenance qualifies");

    let result = Solver::new(IncrementScorePhase { max_score: 0 })
        .with_qualified_candidate_trace_run_provenance(qualified.clone())
        .solve(director, Some(&config));
    let trace = result
        .stats
        .snapshot()
        .candidate_trace
        .expect("enabled trace is retained in final telemetry");

    assert_eq!(trace.header.configured_input, config.canonical_toml());
    assert_eq!(trace.require_qualified_run_provenance(), Ok(&qualified));
    assert_eq!(
        trace.provenance_status().qualification,
        CandidateTraceQualificationStatus::Qualified,
    );
}

#[test]
fn solve_end_reports_feasibility() {
    use std::sync::atomic::AtomicBool;
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    struct Capture(Arc<AtomicBool>);

    impl Subscriber for Capture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut end = false;
            let mut feasible = None;
            event.record(
                &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| match field.name()
                {
                    "event" => end = format!("{value:?}") == "\"solve_end\"",
                    "feasible" => feasible = Some(format!("{value:?}")),
                    _ => {}
                },
            );
            if end {
                assert_eq!(feasible.as_deref(), Some("true"));
                self.0.store(true, Ordering::SeqCst);
            }
        }
    }

    let seen = Arc::new(AtomicBool::new(false));
    tracing::subscriber::with_default(Capture(Arc::clone(&seen)), || {
        tracing::callsite::rebuild_interest_cache();
        run_zero_variable_solver();
    });
    assert!(seen.load(Ordering::SeqCst));
}
