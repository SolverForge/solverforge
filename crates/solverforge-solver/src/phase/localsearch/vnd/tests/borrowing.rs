use super::*;
use crate::heuristic::selector::move_selector::UnitResourceCursor;

struct Neighborhood {
    candidate: InterruptMove,
    opens: usize,
}

impl VndSource<InterruptPlan, (), InterruptMove> for Neighborhood {
    type Move<'step> = &'step InterruptMove;
    type Resources<'step> = ();
    type Cursor<'step> = UnitResourceCursor<ArenaMoveCursor<InterruptPlan, &'step InterruptMove>>;

    fn open_step<'step, D: Director<InterruptPlan>>(
        &'step mut self,
        shared: &'step mut InterruptMove,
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
