//! Interrupt nested and windowed trials at an actual score call, not a reported charge.

mod limits;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

use solverforge_core::domain::SolutionDescriptor;
use solverforge_core::score::SoftScore;
use solverforge_scoring::{ConstraintMetadata, Director, DirectorScoreState, ScoreDirector};

use super::super::support::{fixed, queen_constraints, starting_solution, QueenMove};
use super::{
    create_nqueens_descriptor, EvaluatorPool, MoveCandidateRef, NQueensSolution, SolverScope,
};
use crate::heuristic::r#move::compound_scalar::{CompoundScalarEdit, CompoundScalarMove};
use crate::heuristic::r#move::list_kernel::{Control, RepairBudget};
use crate::heuristic::r#move::{Move, SequentialCompositeMoveRef};
use crate::heuristic::selector::move_selector::{
    ArenaMoveCursor, CandidateId, MoveCursor, MoveStreamContext, ResourceMoveCursor,
};
use crate::phase::localsearch::phase::solve_local_search_with_evaluator;
use crate::phase::localsearch::{AcceptedCountForager, HillClimbingAcceptor, MoveCursorSource};

type Interval = CompoundScalarMove<'static, NQueensSolution>;

#[derive(Debug)]
struct Intervals;
struct Cursor(ArenaMoveCursor<NQueensSolution, Interval>);

impl MoveCursorSource<NQueensSolution, Interval> for Intervals {
    type Resources = ();
    type Cursor<'a> = Cursor;

    fn open_cursor<D: Director<NQueensSolution>>(
        &mut self,
        _: &mut (),
        _: &D,
        _: MoveStreamContext,
    ) -> Cursor {
        Cursor(ArenaMoveCursor::from_moves((0..4).map(|slot| {
            let edits = (0..3)
                .map(|offset| {
                    CompoundScalarEdit::static_edit(
                        0,
                        3 * slot + offset,
                        0,
                        "row",
                        Some(0),
                        |s: &NQueensSolution, i, _| s.queens[i].row.map(|r| r as usize),
                        |s, i, _, v| s.queens[i].row = v.map(|r| r as i64),
                        None,
                    )
                })
                .collect();
            Interval::interval_trial("interval", edits, vec![1, 2, 3])
        })))
    }
}

impl ResourceMoveCursor<NQueensSolution, Interval, ()> for Cursor {
    type View<'v>
        = MoveCandidateRef<'v, NQueensSolution, Interval>
    where
        Self: 'v,
        Interval: 'v;

    fn is_interval(_: &Interval) -> bool {
        true
    }
    fn is_repair(_: &Interval) -> bool {
        true
    }
    fn trial_interval<D: Director<NQueensSolution>, F: Fn() -> bool>(
        m: &Interval,
        d: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> Option<(SoftScore, usize)> {
        let mark = d.snapshot_score_state();
        let mut before = Vec::new();
        assert_ne!(d.penalized_rows(0, None, &mut before), 0);
        let result = m.trial_prefixes(d, budget);
        let mut after = Vec::new();
        assert_ne!(d.penalized_rows(0, None, &mut after), 0);
        assert_eq!(after, before);
        assert_eq!(d.snapshot_score_state(), mark);
        result
    }
    fn next_candidate_with_resources<D: Director<NQueensSolution>>(
        &mut self,
        d: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        self.0.next_candidate(d.working_solution())
    }
    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, NQueensSolution, Interval>> {
        self.0.candidate(id)
    }
    fn take_candidate(&mut self, _: CandidateId) -> Interval {
        panic!("interrupted step selected a winner")
    }
    fn apply_owned_candidate<D: Director<NQueensSolution>>(&mut self, _: CandidateId, _: &mut D) {
        panic!("interrupted step committed a winner")
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.0.release_candidate(id)
    }
    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

fn score_from_rows(solution: &NQueensSolution) -> SoftScore {
    let penalty = solution
        .queens
        .iter()
        .map(|q| (q.row.unwrap() * 3 + q.column * 7) % 11)
        .sum::<i64>();
    SoftScore::of(-penalty)
}

struct Meter {
    calls: AtomicU64,
    stop_at: u64,
    cancel: AtomicBool,
    changes: [AtomicU64; 12],
}

struct Counted<'a, D> {
    inner: D,
    meter: &'a Meter,
    pending: [bool; 12],
}

impl<D: Director<NQueensSolution>> Director<NQueensSolution> for Counted<'_, D> {
    fn penalized_rows(
        &self,
        descriptor: usize,
        subset: Option<&[usize]>,
        rows: &mut Vec<usize>,
    ) -> usize {
        self.inner.penalized_rows(descriptor, subset, rows)
    }
    fn calculate_score(&mut self) -> SoftScore {
        assert_eq!(self.pending, [false; 12]);
        let score = self.inner.calculate_score();
        assert_eq!(score, score_from_rows(self.working_solution()));
        if self.meter.calls.fetch_add(1, SeqCst) + 1 == self.meter.stop_at {
            self.meter.cancel.store(true, SeqCst);
        }
        score
    }
    fn before_variable_changed(&mut self, descriptor: usize, row: usize) {
        assert!(!std::mem::replace(&mut self.pending[row], true));
        self.inner.before_variable_changed(descriptor, row);
    }
    fn after_variable_changed(&mut self, descriptor: usize, row: usize) {
        assert!(std::mem::take(&mut self.pending[row]));
        self.inner.after_variable_changed(descriptor, row);
        self.meter.changes[row].fetch_add(1, SeqCst);
    }
    fn snapshot_score_state(&self) -> DirectorScoreState<SoftScore> {
        self.inner.snapshot_score_state()
    }
    fn restore_score_state(&mut self, state: DirectorScoreState<SoftScore>) {
        assert_eq!(self.pending, [false; 12]);
        self.inner.restore_score_state(state);
    }
    fn fork_replica(&self) -> Option<Self> {
        Some(Self {
            inner: self.inner.fork_replica()?,
            meter: self.meter,
            pending: [false; 12],
        })
    }
    fn working_solution(&self) -> &NQueensSolution {
        self.inner.working_solution()
    }
    fn working_solution_mut(&mut self) -> &mut NQueensSolution {
        self.inner.working_solution_mut()
    }
    fn solution_descriptor(&self) -> &SolutionDescriptor {
        self.inner.solution_descriptor()
    }
    fn clone_working_solution(&self) -> NQueensSolution {
        self.inner.clone_working_solution()
    }
    fn entity_count(&self, descriptor: usize) -> Option<usize> {
        self.inner.entity_count(descriptor)
    }
    fn total_entity_count(&self) -> Option<usize> {
        self.inner.total_entity_count()
    }
    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>> {
        self.inner.constraint_metadata()
    }
}

fn interrupt(stop_at: u64, pair_evaluators: Option<usize>) {
    let descriptor = create_nqueens_descriptor();
    let meter = Meter {
        calls: AtomicU64::new(0),
        stop_at,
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
    let director = Counted {
        inner,
        meter: &meter,
        pending: [false; 12],
    };
    let mut scope = SolverScope::new(director).with_terminate(Some(&meter.cancel));
    scope.start_solving();
    let generation = scope.working_solution_generation();
    let mut pool = EvaluatorPool::new(2);
    let (generated, evaluated, touched, replicas) = if let Some(count) = pair_evaluators {
        let mut source = Pair;
        let mut acceptor = HillClimbingAcceptor::new();
        let mut forager = AcceptedCountForager::new(1, false);
        if count == 1 {
            crate::phase::localsearch::solve_local_search_with_resources(
                &mut source,
                &mut (),
                &mut acceptor,
                &mut forager,
                Some(1),
                fixed(count),
                &mut scope,
            );
        } else {
            solve_local_search_with_evaluator(
                &mut source,
                &mut (),
                &mut acceptor,
                &mut forager,
                Some(1),
                &mut pool,
                &mut scope,
            );
        }
        assert_eq!(scope.stats().moves_accepted(), 0);
        (1, 1, (stop_at - 1).min(2), count - 1)
    } else {
        solve_local_search_with_evaluator(
            &mut Intervals,
            &mut (),
            &mut HillClimbingAcceptor::new(),
            &mut AcceptedCountForager::new(4, false),
            Some(1),
            &mut pool,
            &mut scope,
        );
        (4, 3, stop_at - 1, 1)
    };
    assert!(meter.cancel.load(SeqCst));
    assert_eq!(meter.calls.load(SeqCst), stop_at);
    for (row, changes) in meter.changes.iter().enumerate() {
        let expected = if (row as u64) < touched { 2 } else { 0 };
        assert_eq!(changes.load(SeqCst), expected, "row {row}, stop {stop_at}");
    }
    let stats = scope.stats();
    assert_eq!(stats.score_calculations(), stop_at);
    assert_eq!(stats.moves_generated(), generated);
    assert_eq!(stats.moves_evaluated(), evaluated);
    assert_eq!(stats.moves_speculative(), generated - evaluated);
    assert_eq!(stats.moves_applied(), 0);
    assert_eq!(scope.working_solution_generation(), generation);
    assert_eq!(pool.replicas().count(), replicas);
    let original = starting_solution();
    let baseline = Some(score_from_rows(&original));
    for d in std::iter::once(scope.score_director()).chain(pool.replicas()) {
        assert_eq!(d.pending, [false; 12]);
        let solution = d.working_solution();
        assert!(solution
            .queens
            .iter()
            .map(|q| q.row)
            .eq(original.queens.iter().map(|q| q.row)));
        assert_eq!(solution.score, baseline);
        assert_eq!(d.snapshot_score_state().committed_score, baseline);
        assert_eq!(Some(score_from_rows(solution)), baseline);
    }
}

#[test]
fn interrupted_second_window_charges_consumed_and_speculative_prefixes_once() {
    // One Rayon worker fixes slot order while retaining the two-slot dispatch
    // and settlement path. Interrupt after each score in either slot.
    let first_window = 1 + 2 * 3;
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(|| {
            for endpoint in 1..=6 {
                interrupt(first_window + endpoint, None);
            }
        });
    // At the last score no peer can spend more units, regardless of scheduling.
    rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap()
        .install(|| interrupt(first_window + 6, None));
}

#[derive(Debug)]
struct Pair;
struct PairCursor {
    left: QueenMove,
    right: ArenaMoveCursor<NQueensSolution, QueenMove>,
}

impl MoveCursorSource<NQueensSolution, QueenMove> for Pair {
    type Resources = ();
    type Cursor<'a> = PairCursor;

    fn open_cursor<D: Director<NQueensSolution>>(
        &mut self,
        _: &mut (),
        _: &D,
        _: MoveStreamContext,
    ) -> PairCursor {
        PairCursor {
            left: super::queen_move(0, 0),
            right: ArenaMoveCursor::from_moves(std::iter::once(super::queen_move(1, 0))),
        }
    }
}

impl ResourceMoveCursor<NQueensSolution, QueenMove, ()> for PairCursor {
    type View<'v>
        = MoveCandidateRef<'v, NQueensSolution, QueenMove>
    where
        Self: 'v,
        QueenMove: 'v;

    fn is_repair(_: &QueenMove) -> bool {
        true
    }

    fn trial<D: Director<NQueensSolution>, F: Fn() -> bool>(
        m: &QueenMove,
        d: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> <QueenMove as Move<NQueensSolution>>::Undo {
        let undo = m.do_move(d);
        assert_eq!(d.working_solution().queens[0].row, Some(0));
        if budget.score() {
            d.calculate_score();
        }
        undo
    }

    fn next_candidate_with_resources<D: Director<NQueensSolution>>(
        &mut self,
        d: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        self.right.next_candidate(d.working_solution())
    }

    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, NQueensSolution, QueenMove>> {
        let MoveCandidateRef::Borrowed(right) = self.right.candidate(id)? else {
            unreachable!()
        };
        Some(MoveCandidateRef::Sequential(
            SequentialCompositeMoveRef::from_parts(
                &self.left,
                right,
                0,
                &[0, 1],
                "pair",
                None,
                false,
            ),
        ))
    }

    fn take_candidate(&mut self, _: CandidateId) -> QueenMove {
        panic!("a pair commits through its borrowed children")
    }
    fn apply_owned_candidate<D: Director<NQueensSolution>>(&mut self, id: CandidateId, d: &mut D) {
        let right = self.right.take_candidate(id);
        self.left.do_move(d);
        right.do_move(d);
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.right.release_candidate(id)
    }
    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

#[test]
fn nested_pair_cancellation_charges_each_internal_and_outer_score_once() {
    // Baseline, left preview, right preview, then the outer candidate score.
    for evaluators in [1, 2] {
        for stop_at in 2..=4 {
            interrupt(stop_at, Some(evaluators));
        }
    }
}
