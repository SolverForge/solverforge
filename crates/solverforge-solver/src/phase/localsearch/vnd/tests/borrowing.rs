use super::*;
use crate::heuristic::selector::move_selector::UnitResourceCursor;

struct Neighborhood {
    candidate: InterruptMove,
    opens: usize,
}

impl crate::phase::localsearch::step_source::StepMoves<InterruptPlan, ()> for Neighborhood {
    type Move<'step> = &'step InterruptMove;
}

impl StepSource<InterruptPlan, (), InterruptMove> for Neighborhood {
    type Storage = ();
    type Resources<'step> = ();
    type View<'step> = ();
    fn adaptive(&mut self) -> bool {
        false
    }
    fn layout(&mut self) -> Vec<Vec<usize>> {
        Vec::new()
    }
    type Cursor<'step> = UnitResourceCursor<ArenaMoveCursor<InterruptPlan, &'step InterruptMove>>;

    fn open_step<'step, D: Director<InterruptPlan>>(
        &'step mut self,
        shared: &'step mut InterruptMove,
        _: &'step mut Self::Storage,
        director: &D,
        _: MoveStreamContext,
    ) -> (Self::Cursor<'step>, ()) {
        self.opens += 1;
        shared.score = director.working_solution().value.min(2) + 1;
        let cursor = ArenaMoveCursor::from_moves([&self.candidate, &*shared]);
        (UnitResourceCursor::new(cursor), ())
    }
}

#[test]
fn vnd_reborrows_the_active_neighborhood_and_shared_moves_after_each_commit() {
    let mut neighborhoods = [2, 4].map(|score| Neighborhood {
        candidate: InterruptMove {
            doable: true,
            score,
        },
        opens: 0,
    });
    let mut shared = InterruptMove {
        doable: true,
        score: 0,
    };
    let mut scope = SolverScope::new(InterruptDirector::new());
    solve_vnd_with_resources(
        &mut neighborhoods,
        &mut shared,
        None,
        ScoreTieBreak::First,
        &mut scope,
    );

    assert_eq!(scope.working_solution().value, 4);
    assert_eq!(scope.stats().moves_applied(), 3);
    assert_eq!(neighborhoods.map(|source| source.opens), [4, 2]);
    assert_eq!(shared.score, 3);
}

#[test]
fn local_search_reborrows_both_sources_after_the_first_winner() {
    use crate::phase::localsearch::{
        parallel::EvaluationPolicy, solve_local_search_with_resources, AcceptedCountForager,
        HillClimbingAcceptor,
    };
    let mut source = Neighborhood {
        candidate: InterruptMove {
            doable: true,
            score: 2,
        },
        opens: 0,
    };
    let mut shared = InterruptMove {
        doable: true,
        score: 0,
    };
    let mut scope = SolverScope::new(InterruptDirector::new());
    scope.start_solving();
    solve_local_search_with_resources(
        &mut source,
        &mut shared,
        &mut HillClimbingAcceptor::new(),
        &mut AcceptedCountForager::new(2, false),
        Some(2),
        EvaluationPolicy::Sequential,
        &mut scope,
    );
    assert_eq!(source.opens, 2);
    assert_eq!(shared.score, 3);
    assert_eq!(scope.stats().moves_applied(), 2);
    assert_eq!(scope.working_solution().value, 3);
}
