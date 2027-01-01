use super::support::{fixed, forkable_director};
use crate::heuristic::r#move::compound_scalar::{CompoundScalarEdit, CompoundScalarMove};
use crate::heuristic::r#move::list_kernel::RepairBudget;
use crate::heuristic::selector::move_selector::{
    ArenaMoveCursor, CandidateId, MoveCandidateRef, MoveCursor, MoveStreamContext,
    ResourceMoveCursor,
};
use crate::phase::localsearch::{
    solve_local_search_with_resources, AcceptedCountForager, HillClimbingAcceptor, MoveCursorSource,
};
use crate::scope::SolverScope;
use crate::test_utils::{create_nqueens_descriptor, NQueensSolution};
use solverforge_core::score::SoftScore;
use solverforge_scoring::Director;

type Interval = CompoundScalarMove<'static, NQueensSolution>;

fn edits(rows: &[usize]) -> Vec<CompoundScalarEdit<'static, NQueensSolution>> {
    rows.iter()
        .enumerate()
        .map(|(index, &row)| {
            CompoundScalarEdit::static_edit(
                0,
                index,
                0,
                "row",
                Some(row),
                |s: &NQueensSolution, i, _| s.queens[i].row.map(|r| r as usize),
                |s, i, _, v| s.queens[i].row = v.map(|r| r as i64),
                None,
            )
        })
        .collect()
}

#[derive(Debug)]
struct Source {
    replace_prefix: bool,
}
struct Cursor(ArenaMoveCursor<NQueensSolution, Interval>);

impl MoveCursorSource<NQueensSolution, Interval> for Source {
    fn adaptive_search(&self) -> bool {
        true
    }
    fn choice_layout(&self) -> Vec<Vec<usize>> {
        vec![vec![0, 0]]
    }
    type Resources = ();
    type Cursor<'a> = Cursor;
    fn open_cursor<D: Director<NQueensSolution>>(
        &mut self,
        _: &mut (),
        _: &D,
        _: MoveStreamContext,
    ) -> Cursor {
        let last = if self.replace_prefix {
            edits(&[0, 5])
        } else {
            edits(&[1])
        };
        Cursor(ArenaMoveCursor::from_moves([
            Interval::new("ordinary", edits(&[2])),
            Interval::interval_trial("interval", edits(&[0, 2, 2]), vec![1, 2, 3]),
            Interval::new("ordinary", last),
        ]))
    }
}

impl ResourceMoveCursor<NQueensSolution, Interval, ()> for Cursor {
    type View<'v>
        = MoveCandidateRef<'v, NQueensSolution, Interval>
    where
        Self: 'v,
        Interval: 'v;

    fn is_interval(m: &Interval) -> bool {
        m.prefix_ends().is_some()
    }
    fn is_repair(m: &Interval) -> bool {
        Self::is_interval(m)
    }
    fn trial_interval<D: Director<NQueensSolution>, F: Fn() -> bool>(
        m: &Interval,
        d: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> Option<(SoftScore, usize)> {
        m.trial_prefixes(d, budget)
    }
    fn select_prefix(m: &mut Interval, end: usize) {
        assert_eq!(end, 2);
        m.select_prefix(end);
    }
    fn next_candidate_with_resources<D: Director<NQueensSolution>>(
        &mut self,
        d: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        self.0.next_candidate(d.working_solution())
    }
    fn pull_observed<D: Director<NQueensSolution>>(
        &mut self,
        director: &mut D,
        resources: &mut (),
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        let id = self.next_candidate_with_resources(director, resources)?;
        if let Some(ledger) = work.ledger() {
            let interval = matches!(self.candidate(id), Some(MoveCandidateRef::Borrowed(m)) if Self::is_interval(m));
            ledger.attempt(0, usize::from(interval), true, false);
        }
        Some(id)
    }
    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, NQueensSolution, Interval>> {
        self.0.candidate(id)
    }
    fn take_candidate(&mut self, id: CandidateId) -> Interval {
        self.0.take_candidate(id)
    }
    fn apply_owned_candidate<D: Director<NQueensSolution>>(&mut self, id: CandidateId, d: &mut D) {
        self.0.apply_owned_candidate(id, d);
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.0.release_candidate(id)
    }
    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

#[test]
fn speculative_interval_charges_each_endpoint_without_changing_the_winner() {
    let descriptor = create_nqueens_descriptor();
    let solution = NQueensSolution::with_rows(&[3, 1, 4, 1, 5, 2]);
    let mut scope = SolverScope::new(forkable_director!(solution, &descriptor));
    scope.start_solving();
    solve_local_search_with_resources(
        &mut Source {
            replace_prefix: false,
        },
        &mut (),
        &mut HillClimbingAcceptor::new(),
        &mut AcceptedCountForager::new(1, false),
        Some(1),
        fixed(3),
        &mut scope,
    );
    assert_eq!(scope.working_solution().queens[0].row, Some(2));
    assert_eq!(scope.working_solution().queens[1].row, Some(1));
    assert_eq!(scope.stats().moves_evaluated(), 1);
    assert_eq!(scope.stats().moves_speculative(), 2);
    assert_eq!(scope.stats().score_calculations(), 1 + 2 + 3);
}

#[test]
fn interval_winner_keeps_only_its_scored_prefix_until_replaced() {
    let descriptor = create_nqueens_descriptor();
    for count in [1, 2] {
        for replace_prefix in [false, true] {
            let solution = NQueensSolution::with_rows(&[3, 1, 4, 1, 5, 2]);
            let mut scope = SolverScope::new(forkable_director!(solution, &descriptor));
            scope.start_solving();
            use crate::stats::{
                CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTraceIdentity,
                CandidateTracePhasePlan,
            };
            scope.enable_candidate_trace(
                CandidateTraceHeader::new(
                    "[candidate_trace]\nmax_entries = 3\n".to_string(),
                    CandidateTraceExecutionPolicy::known(
                        "test.interval",
                        std::iter::empty::<(String, String)>(),
                    ),
                    CandidateTracePhasePlan::opaque("test.interval"),
                    None,
                ),
                3,
            );
            solve_local_search_with_resources(
                &mut Source { replace_prefix },
                &mut (),
                &mut HillClimbingAcceptor::new(),
                &mut AcceptedCountForager::new(3, false),
                Some(1),
                fixed(count),
                &mut scope,
            );
            let trace = scope.stats().snapshot().candidate_trace.unwrap();
            let Some(CandidateTraceIdentity::Composite(interval)) = &trace.pulls[1].identity else {
                panic!("expected a compound interval");
            };
            assert_eq!(interval.children.len(), 2);
            let work = trace
                .search_choices()
                .find(|row| row.lane == 1)
                .unwrap()
                .work;
            // All three edits and scores were tried, only two rows were selected.
            assert_eq!((work.probes, work.scores), (3, 3));
            assert_eq!(work.endpoints, 2);
            let result = scope.working_solution();
            assert_eq!(result.queens[0].row, Some(0));
            assert_eq!(
                result.queens[1].row,
                Some(if replace_prefix { 5 } else { 2 })
            );
            assert_eq!(result.queens[2].row, Some(4));
            let penalty = result
                .queens
                .iter()
                .map(|q| (q.row.unwrap() * 3 + q.column * 7) % 11)
                .sum::<i64>();
            assert_eq!(result.score, Some(SoftScore::of(-penalty)));
            assert_eq!(scope.stats().moves_evaluated(), 3);
            assert_eq!(scope.stats().moves_applied(), 1);
            // Phase baseline, two ordinary trials and three legal endpoints.
            assert_eq!(scope.stats().score_calculations(), 1 + 2 + 3);
        }
    }
}
