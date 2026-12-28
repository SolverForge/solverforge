/// Sets the score field like `ScoreFieldMove` and reports every trial as
/// having only reversed whole lists.
#[derive(Clone, Copy, Debug)]
struct ReversingMove(i64);

impl Move<TestSolution> for ReversingMove {
    type Undo = <ScoreFieldMove as Move<TestSolution>>::Undo;

    fn is_doable<D: Director<TestSolution>>(&self, score_director: &D) -> bool {
        ScoreFieldMove(self.0).is_doable(score_director)
    }

    fn do_move<D: Director<TestSolution>>(&self, score_director: &mut D) -> Self::Undo {
        ScoreFieldMove(self.0).do_move(score_director)
    }

    fn undo_move<D: Director<TestSolution>>(&self, score_director: &mut D, undo: Self::Undo) {
        ScoreFieldMove(self.0).undo_move(score_director, undo);
    }

    fn left_lists_reversed<D: Director<TestSolution>>(&self, _undo: &Self::Undo, _: &D) -> bool {
        true
    }

    fn descriptor_index(&self) -> usize {
        0
    }

    fn entity_indices(&self) -> &[usize] {
        &[0]
    }

    fn variable_name(&self) -> &str {
        "score"
    }

    fn tabu_signature<D: Director<TestSolution>>(
        &self,
        score_director: &D,
    ) -> Cow<'_, crate::heuristic::r#move::MoveTabuSignature> {
        Cow::Owned(
            ScoreFieldMove(self.0)
                .tabu_signature(score_director)
                .into_owned(),
        )
    }
}

#[derive(Debug)]
struct ReversingSelector(Vec<i64>);

impl MoveSelector<TestSolution, ReversingMove> for ReversingSelector {
    type Cursor<'a>
        = ArenaMoveCursor<TestSolution, ReversingMove>
    where
        Self: 'a;

    fn open_cursor<'a, D: Director<TestSolution>>(
        &'a self,
        _score_director: &D,
    ) -> Self::Cursor<'a> {
        ArenaMoveCursor::from_moves(self.0.iter().copied().map(ReversingMove))
    }

    fn size<D: Director<TestSolution>>(&self, _score_director: &D) -> usize {
        self.0.len()
    }
}

/// The first trial only reverses lists and keeps the score: it is not a
/// candidate, so the one accepted slot goes to the reversal that changes the
/// score.
#[test]
fn reversal_that_keeps_the_score_is_not_doable() {
    let director = ScoreFieldDirector::new();
    let mut solver_scope = SolverScope::new(director);
    solver_scope.start_solving();

    let move_selector = ReversingSelector(vec![0, -2]);
    let acceptor = AlwaysAcceptAcceptor;
    let forager: AcceptedCountForager<_> = AcceptedCountForager::new(1, false);
    let mut phase: LocalSearchPhase<_, ReversingMove, _, _, _> =
        LocalSearchPhase::new(move_selector, acceptor, forager, Some(1));

    phase.solve(&mut solver_scope);

    assert_eq!(solver_scope.stats().moves_evaluated(), 2);
    assert_eq!(solver_scope.stats().moves_applied(), 1);
    assert_eq!(
        solver_scope.working_solution().score,
        Some(SoftScore::of(-2))
    );
}

#[test]
fn parallel_reversal_that_keeps_the_score_is_not_doable() {
    let mut director = ScoreFieldDirector::new();

    let outcome = crate::phase::localsearch::evaluation::run_trial(
        &MoveCandidateRef::Borrowed(&ReversingMove(0)),
        &mut director,
        SoftScore::ZERO,
    );
    assert!(matches!(
        outcome,
        crate::phase::localsearch::evaluation::TrialOutcome::NotDoable(
            crate::phase::localsearch::evaluation::Discard::Reversal
        )
    ));
    let outcome = crate::phase::localsearch::evaluation::run_trial(
        &MoveCandidateRef::Borrowed(&ReversingMove(-2)),
        &mut director,
        SoftScore::ZERO,
    );
    assert!(matches!(
        outcome,
        crate::phase::localsearch::evaluation::TrialOutcome::Scored(score) if score == SoftScore::of(-2)
    ));
}
#[test]
fn discarded_reversal_spends_the_last_score_in_both_evaluators() {
    for policy in [EvaluationPolicy::Sequential, EvaluationPolicy::Fixed(2)] {
        let mut scope = SolverScope::new(ScoreFieldDirector::new());
        scope.start_solving();
        scope.inphase_score_calc_count_limit = Some(2);
        solve_local_search_with_resources(
            &mut SelectorCursorSource::new(ReversingSelector(vec![0, 7])),
            &mut (),
            &mut AlwaysAcceptAcceptor,
            &mut AcceptedCountForager::new(1, false),
            Some(1),
            policy,
            &mut scope,
        );
        assert_eq!(scope.stats().score_calculations(), 2, "{policy:?}");
        assert_eq!(scope.stats().moves_evaluated(), 1, "{policy:?}");
        assert_eq!(scope.stats().moves_applied(), 0);
        assert_eq!(scope.working_solution().score, Some(SoftScore::ZERO));
    }
}

#[test]
fn speculative_score_cost_is_separate_from_consumed_move_count() {
    let mut scope = SolverScope::new(ScoreFieldDirector::new());
    scope.start_solving();
    scope.inphase_score_calc_count_limit = Some(3);
    solve_local_search_with_resources(
        &mut SelectorCursorSource::new(ReversingSelector(vec![3, 4])),
        &mut (),
        &mut AlwaysAcceptAcceptor,
        &mut AcceptedCountForager::new(1, false),
        Some(2),
        EvaluationPolicy::Fixed(2),
        &mut scope,
    );
    assert_eq!(scope.stats().moves_speculative(), 1);
    assert_eq!(scope.stats().moves_evaluated(), 1);
    assert_eq!(scope.stats().score_calculations(), 3);
    assert_eq!(scope.stats().moves_applied(), 1);
    assert_eq!(scope.working_solution().score, Some(SoftScore::of(3)));
}
