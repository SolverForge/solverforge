use crate::heuristic::selector::move_selector::MoveCandidateRef;
use crate::scope::SolverScope;
use crate::test_utils::{create_nqueens_descriptor, thread_allocations, NQueensSolution};

use super::super::{evaluate_window, EvaluatorPool};
use super::support::{forkable_director, starting_solution, QueenMove};

mod interruption;

pub(super) fn queen_move(entity: usize, row: i64) -> QueenMove {
    QueenMove::new(
        entity,
        Some(row),
        crate::test_utils::get_queen_row,
        crate::test_utils::set_queen_row,
        0,
        "row",
        0,
    )
}

#[test]
fn one_pool_evaluates_moves_borrowing_each_steps_children() {
    use crate::heuristic::r#move::SequentialCompositeMoveRef;
    use crate::phase::localsearch::evaluation::{run_trial, TrialOutcome};

    struct PairView<'a>(&'a SequentialCompositeMoveRef<'a, NQueensSolution, QueenMove>);

    let descriptor = create_nqueens_descriptor();
    let mut scope = SolverScope::new(forkable_director!(starting_solution(), &descriptor));
    scope.start_solving();
    let baseline = scope.calculate_score();
    let mut pool = EvaluatorPool::new(2);
    assert!(pool.sync(&scope));
    let mut results = Vec::new();

    for row in [7, 2] {
        let left = queen_move(0, row);
        let right = queen_move(1, 8);
        // The move type itself borrows this step's children, not just the candidate.
        let pair = SequentialCompositeMoveRef::<NQueensSolution, _>::from_parts(
            &left,
            &right,
            0,
            &[0, 1],
            "pair",
            None,
            false,
        );
        evaluate_window(
            &|| false,
            baseline,
            &[PairView(&pair)],
            scope.score_director_mut(),
            &mut pool,
            &mut results,
            |view, d, score, _| run_trial(&MoveCandidateRef::Borrowed(view.0), d, score),
        );
        let mut expected = starting_solution();
        expected.queens[0].row = Some(row);
        expected.queens[1].row = Some(8);
        let score = forkable_director!(expected, &descriptor).calculate_score();
        assert!(matches!(
            results.as_slice(),
            [Some((TrialOutcome::Scored(actual), _, _))] if *actual == score
        ));
        assert_eq!(scope.calculate_score(), baseline);
    }
    assert_eq!(pool.replicas().count(), 1);
}

#[test]
fn window_dispatch_makes_no_heap_allocations() {
    // One pool thread runs the coordinator and every replica task, so the
    // thread-local counter sees every allocation the window makes.
    let pool_thread = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("test pool must build");
    pool_thread.install(|| {
        let descriptor = create_nqueens_descriptor();
        let mut solver_scope =
            SolverScope::new(forkable_director!(starting_solution(), &descriptor));
        solver_scope.start_solving();
        let reference_score = solver_scope.calculate_score();
        let mut evaluators = EvaluatorPool::<NQueensSolution, _>::new(4);
        evaluators.sync(&solver_scope);

        let moves: Vec<QueenMove> = (0..8).map(|entity| queen_move(entity, 7)).collect();
        let candidates: Vec<_> = moves.iter().map(MoveCandidateRef::Borrowed).collect();
        let mut results = Vec::new();

        // The first window sizes the reused buffers.
        evaluate_window(
            &|| false,
            reference_score,
            &candidates,
            solver_scope.score_director_mut(),
            &mut evaluators,
            &mut results,
            |mov, d, score, budget| {
                crate::phase::localsearch::evaluation::recorded_trial(
                    mov,
                    d,
                    score,
                    |m, d, _| crate::heuristic::r#move::Move::do_move(m, d),
                    |m, d, u, _| crate::heuristic::r#move::Move::undo_move(m, d, u),
                    budget,
                )
            },
        );
        let before = thread_allocations();
        evaluate_window(
            &|| false,
            reference_score,
            &candidates,
            solver_scope.score_director_mut(),
            &mut evaluators,
            &mut results,
            |mov, d, score, budget| {
                crate::phase::localsearch::evaluation::recorded_trial(
                    mov,
                    d,
                    score,
                    |m, d, _| crate::heuristic::r#move::Move::do_move(m, d),
                    |m, d, u, _| crate::heuristic::r#move::Move::undo_move(m, d, u),
                    budget,
                )
            },
        );

        assert_eq!(thread_allocations() - before, 0);
        assert!(results.iter().all(Option::is_some));
    });
}
#[test]
fn interrupted_pair_windows_restore_all_directors_and_reuse_slots() {
    use crate::heuristic::r#move::SequentialCompositeMoveRef;
    use crate::phase::localsearch::evaluation::TrialOutcome;
    use std::sync::atomic::{AtomicUsize, Ordering};
    rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap()
        .install(|| {
            let descriptor = create_nqueens_descriptor();
            let mut scope = SolverScope::new(forkable_director!(starting_solution(), &descriptor));
            scope.start_solving();
            let baseline = scope.calculate_score();
            let mut pool = EvaluatorPool::<NQueensSolution, _>::new(2);
            pool.sync(&scope);
            let left = queen_move(0, 7);
            let right = queen_move(1, 8);
            let candidates: Vec<_> = (0..8)
                .map(|_| {
                    MoveCandidateRef::Sequential(SequentialCompositeMoveRef::from_parts(
                        &left,
                        &right,
                        0,
                        &[0, 1],
                        "pair",
                        None,
                        false,
                    ))
                })
                .collect();
            let mut results = vec![];
            let mut expected = starting_solution();
            expected.queens[0].row = Some(7);
            expected.queens[1].row = Some(8);
            let score = forkable_director!(expected, &descriptor).calculate_score();
            for boundary in 1..=5 {
                let calls = [AtomicUsize::new(0), AtomicUsize::new(0)];
                let stop = || {
                    (calls[rayon::current_thread_index().unwrap()].fetch_add(1, Ordering::Relaxed)
                        + 1)
                    .is_multiple_of(boundary)
                };
                evaluate_window(
                    &stop,
                    baseline,
                    &candidates,
                    scope.score_director_mut(),
                    &mut pool,
                    &mut results,
                    |mov, d, score, budget| {
                        crate::phase::localsearch::evaluation::recorded_trial(
                            mov,
                            d,
                            score,
                            |m, d, _| crate::heuristic::r#move::Move::do_move(m, d),
                            |m, d, u, _| crate::heuristic::r#move::Move::undo_move(m, d, u),
                            budget,
                        )
                    },
                );
                for result in &results {
                    let (outcome, _, record) = result.as_ref().unwrap();
                    let TrialOutcome::Interrupted { scored, applied } = outcome else {
                        panic!("pair admitted at stop boundary {boundary}");
                    };
                    assert_eq!(*applied, boundary >= 2);
                    assert_eq!(*scored, boundary >= 4);
                    assert_eq!(record.scores, 0, "pair has no internal scores");
                }
                let (_, replicas) = pool.parts_mut();
                for director in std::iter::once(scope.score_director_mut())
                    .chain(replicas.iter_mut().map(|r| &mut r.director))
                {
                    assert_eq!(director.working_solution().queens[0].row, Some(3));
                    assert_eq!(director.working_solution().queens[1].row, Some(1));
                    assert_eq!(director.calculate_score(), baseline);
                }
                evaluate_window(
                    &|| false,
                    baseline,
                    &candidates,
                    scope.score_director_mut(),
                    &mut pool,
                    &mut results,
                    |mov, d, score, budget| {
                        crate::phase::localsearch::evaluation::recorded_trial(
                            mov,
                            d,
                            score,
                            |m, d, _| crate::heuristic::r#move::Move::do_move(m, d),
                            |m, d, u, _| crate::heuristic::r#move::Move::undo_move(m, d, u),
                            budget,
                        )
                    },
                );
                assert!(results
                    .iter()
                    .all(|r| matches!(r,Some((TrialOutcome::Scored(s),_,_)) if *s==score)));
            }
        });
}
