//! Finite score limits across a nested pair, counted at the director.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

use solverforge_scoring::{Director, ScoreDirector};

use super::{
    create_nqueens_descriptor, fixed, queen_constraints, score_from_rows,
    solve_local_search_with_evaluator, starting_solution, AcceptedCountForager, Counted,
    EvaluatorPool, HillClimbingAcceptor, Meter, NQueensSolution, Pair, SolverScope,
};
use crate::phase::localsearch::solve_local_search_with_resources;

// The pair needs three scores after the baseline: left, right and outer.
const EXACT: u64 = 4;

fn solve_with_limit(limit: u64, evaluators: usize) {
    let descriptor = create_nqueens_descriptor();
    let meter = Meter {
        calls: AtomicU64::new(0),
        stop_at: u64::MAX,
        cancel: AtomicBool::new(false),
        changes: [const { AtomicU64::new(0) }; 12],
    };
    let solution = starting_solution();
    let constraints = queen_constraints(&solution);
    let inner = ScoreDirector::with_replicas(
        solution,
        constraints,
        queen_constraints,
        &descriptor,
        |s: &NQueensSolution, _| s.queens.len(),
    );
    let mut scope = SolverScope::new(Counted {
        inner,
        meter: &meter,
        pending: [false; 12],
    });
    scope.inphase_score_calc_count_limit = Some(limit);
    scope.start_solving();
    let generation = scope.working_solution_generation();
    let mut pool = EvaluatorPool::new(evaluators);
    let mut acceptor = HillClimbingAcceptor::new();
    let mut forager = AcceptedCountForager::new(1, false);
    if evaluators == 1 {
        solve_local_search_with_resources(
            &mut Pair,
            &mut (),
            &mut acceptor,
            &mut forager,
            Some(1),
            fixed(1),
            &mut scope,
        );
    } else {
        solve_local_search_with_evaluator(
            &mut Pair,
            &mut (),
            &mut acceptor,
            &mut forager,
            Some(1),
            &mut pool,
            &mut scope,
        );
    }

    // With nothing left after the baseline, no step opens and no replica forks.
    let tried = u64::from(limit > 1);
    let committed = u64::from(limit == EXACT);
    let replicas = tried * (evaluators as u64 - 1);
    assert_eq!(pool.replicas().count() as u64, replicas);
    let stats = scope.stats();
    assert_eq!(stats.score_calculations(), limit);
    assert_eq!(stats.moves_generated(), tried);
    assert_eq!(stats.moves_evaluated(), tried);
    assert_eq!(stats.moves_speculative(), 0);
    assert_eq!(stats.moves_accepted(), committed);
    assert_eq!(stats.moves_applied(), committed);
    assert_eq!(scope.working_solution_generation(), generation + committed);
    // A commit rereads its known score once per director, outside the limit.
    assert_eq!(
        meter.calls.load(SeqCst),
        limit + committed * (1 + replicas),
        "limit {limit}, evaluators {evaluators}"
    );
    for (row, changes) in meter.changes.iter().enumerate() {
        let expected = if row < 2 {
            2 * tried + committed * (1 + replicas)
        } else {
            0
        };
        assert_eq!(changes.load(SeqCst), expected, "row {row}, limit {limit}");
    }
    let mut expected = starting_solution();
    if committed == 1 {
        expected.queens[0].row = Some(0);
        expected.queens[1].row = Some(0);
    }
    let score = Some(score_from_rows(&expected));
    for d in std::iter::once(scope.score_director()).chain(pool.replicas()) {
        assert_eq!(d.pending, [false; 12]);
        let solution = d.working_solution();
        assert!(solution
            .queens
            .iter()
            .map(|q| q.row)
            .eq(expected.queens.iter().map(|q| q.row)));
        assert_eq!(solution.score, score);
        assert_eq!(d.snapshot_score_state().committed_score, score);
    }
}

#[test]
fn nested_pair_commits_only_when_the_score_limit_covers_every_preview() {
    for evaluators in [1, 2] {
        for limit in 1..=EXACT {
            solve_with_limit(limit, evaluators);
        }
    }
}
