// A best-score limit is met only by a complete solution of the whole problem.

use solverforge_config::TerminationConfig;
use solverforge_core::score::SoftScore;

use crate::scope::{PendingControl, SolverScope};
use crate::termination::{BestScoreTermination, Termination};
use crate::test_utils::create_simple_nqueens_director;

#[test]
fn a_partial_solution_does_not_meet_the_limit() {
    let mut scope = SolverScope::new(create_simple_nqueens_director(2));
    let mut termination = BestScoreTermination::new(SoftScore::of(-5));
    scope.install_inphase_best_score_limit(SoftScore::of(-5));
    scope.defer_best_solution_publication();
    let solution = scope.score_director().clone_working_solution();
    scope.set_best_solution(solution, SoftScore::of(0));

    assert!(!termination.is_terminated(&scope));
    assert!(!scope.work_should_stop());
    assert!(!scope.should_terminate_construction());
    assert!(!scope.should_terminate());

    scope.publish_current_solution_as_best();
    assert!(termination.is_terminated(&scope));
    assert!(scope.should_terminate());
}

#[test]
fn a_partial_solution_does_not_meet_a_phase_limit() {
    let mut scope = SolverScope::new(create_simple_nqueens_director(2));
    let solution = scope.score_director().clone_working_solution();
    scope.set_best_solution(solution, SoftScore::of(0));
    let limit = TerminationConfig {
        best_score_limit: Some("-5".to_string()),
        ..TerminationConfig::default()
    };

    scope.defer_best_solution_publication();
    scope.with_phase_termination(Some(&limit), None, |scope| {
        assert_eq!(scope.pending_control(), PendingControl::Continue);
        let (_, stop) = scope.trial_parts();
        assert!(!stop());
    });
    scope.publish_current_solution_as_best();
    scope.with_phase_termination(Some(&limit), None, |scope| {
        assert_eq!(
            scope.pending_control(),
            PendingControl::ConfigTerminationRequested
        );
        let (_, stop) = scope.trial_parts();
        assert!(stop());
    });
}

#[test]
fn a_partition_does_not_check_the_limit() {
    let mut parent = SolverScope::new(create_simple_nqueens_director(4));
    parent.install_inphase_best_score_limit(SoftScore::of(-5));
    let mut partition = parent
        .child_config(None)
        .build_scope(create_simple_nqueens_director(2), 1);
    let solution = partition.score_director().clone_working_solution();
    partition.set_best_solution(solution, SoftScore::of(0));

    assert!(!partition.solve_limit_reached());
    assert!(!partition.should_terminate());
}
