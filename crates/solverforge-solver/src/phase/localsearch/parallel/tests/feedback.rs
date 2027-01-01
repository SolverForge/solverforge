//! A speculative trial finishes first, but the next adaptive turn belongs
//! to the prefix consumed by the first-accepted forager.
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use solverforge_config::UnionSelectionOrder;
use solverforge_scoring::Director;

use super::support::{fixed, forkable_director, QueenMove};
use super::window::queen_move;
use crate::heuristic::r#move::list_kernel::RepairBudget;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveCandidateRef, MoveStreamContext, ResourceMoveCursor,
};
use crate::phase::localsearch::{
    solve_local_search_with_resources, AcceptedCountForager, HillClimbingAcceptor,
    MoveCursorSource, AFTER_OUTPUT,
};
use crate::scope::SolverScope;
use crate::stats::choice::{Observe, TurnTrace, WorkReport, TURN_TRACE};
use crate::stats::{CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan};
use crate::test_utils::{create_nqueens_descriptor, NQueensSolution};

const STEPS: usize = 20;
static OUTPUTS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static PUBLISHED: Condvar = Condvar::new();

const SERIAL: usize = 2;
struct Source<const FIRST: usize> {
    scan_suffix: bool,
}
struct Cursor<const FIRST: usize> {
    scheduler: UnionScheduler<'static>,
    scan_suffix: bool,
    first_entity: usize,
    moves: Vec<Option<QueenMove>>,
}

impl<const FIRST: usize> MoveCursorSource<NQueensSolution, QueenMove> for Source<FIRST> {
    type Resources = ();
    type Cursor<'a> = Cursor<FIRST>;

    fn adaptive_search(&self) -> bool {
        true
    }
    fn choice_layout(&self) -> Vec<Vec<usize>> {
        vec![vec![0, 0]]
    }
    fn open_cursor<D: Director<NQueensSolution>>(
        &mut self,
        _: &mut (),
        _: &D,
        context: MoveStreamContext,
    ) -> Cursor<FIRST> {
        Cursor {
            scheduler: UnionScheduler::new(
                2,
                UnionSelectionOrder::StratifiedRandom,
                context,
                vec![1, 1],
            ),
            scan_suffix: self.scan_suffix,
            first_entity: 2 * context.step_index() as usize,
            moves: Vec::with_capacity(2),
        }
    }
}

impl<const FIRST: usize> ResourceMoveCursor<NQueensSolution, QueenMove, ()> for Cursor<FIRST> {
    type View<'v>
        = MoveCandidateRef<'v, NQueensSolution, QueenMove>
    where
        Self: 'v,
        QueenMove: 'v;

    fn next_candidate_with_resources<D: Director<NQueensSolution>>(
        &mut self,
        _: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        unreachable!("adaptive pulls must carry the phase ledger")
    }
    fn pull_observed<D: Director<NQueensSolution>>(
        &mut self,
        _: &mut D,
        _: &mut (),
        work: &mut impl Observe,
    ) -> Option<CandidateId> {
        self.scheduler.activate(0, work.ledger().unwrap());
        let slot = self.moves.len();
        assert!(slot < 2);
        let entity = self.first_entity + slot;
        // Both children improve, but only the second scans for a zero penalty.
        let (_, id) = self.scheduler.next_observed(2, 0, work, |lane, scan| {
            // Reverse only the discarded lane-zero scan, preserving its move.
            let reverse_scan = self.scan_suffix && slot == 1 && lane == 0;
            let row = (0..11).find_map(|i| {
                let row = if reverse_scan { 10 - i } else { i };
                scan.meter().unwrap().probes += 1;
                let found = if lane == 0 {
                    row == 0
                } else {
                    (row * 3 + entity as i64 * 7) % 11 == 0
                };
                found.then_some(row)
            })?;
            self.moves.push(Some(queen_move(entity, row)));
            Some(CandidateId::new(slot))
        })?;
        Some(id)
    }
    fn trial<D: Director<NQueensSolution>, F: Fn() -> bool>(
        mov: &QueenMove,
        d: &mut D,
        _: &mut RepairBudget<'_, F>,
    ) -> Option<i64> {
        if FIRST != SERIAL {
            let entity = mov.entity_index();
            if entity % 2 != FIRST {
                let start = entity - entity % 2;
                let (outputs, _) = PUBLISHED
                    .wait_timeout_while(OUTPUTS.lock().unwrap(), Duration::from_secs(5), |out| {
                        out.len() <= start
                    })
                    .unwrap();
                assert_eq!(outputs.len(), start + 1, "first trial did not publish");
            }
            AFTER_OUTPUT.set(Some(|index| {
                OUTPUTS.lock().unwrap().push(index);
                PUBLISHED.notify_one();
            }));
        }
        mov.do_move(d)
    }
    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, NQueensSolution, QueenMove>> {
        self.moves[id.index()]
            .as_ref()
            .map(MoveCandidateRef::Borrowed)
    }
    fn take_candidate(&mut self, id: CandidateId) -> QueenMove {
        self.moves[id.index()].take().unwrap()
    }
    fn apply_owned_candidate<D: Director<NQueensSolution>>(&mut self, id: CandidateId, d: &mut D) {
        self.take_candidate(id).do_move(d);
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.moves[id.index()].take().is_some()
    }
    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

fn trace_header() -> CandidateTraceHeader {
    CandidateTraceHeader::new(
        "adaptive turns".to_string(),
        CandidateTraceExecutionPolicy::known("test.turns", std::iter::empty::<(String, String)>()),
        CandidateTracePhasePlan::opaque("test.turns"),
        None,
    )
}

#[test]
fn cancellation_after_trial_publication_overrides_a_legal_move_limit_commit() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    use super::super::EvaluatorPool;
    use crate::phase::localsearch::phase::solve_local_search_with_evaluator;

    static STOP: AtomicBool = AtomicBool::new(false);
    // Keep the publication hook on the installing thread. The move limit
    // reserves one slot, but the committed edit must also reach the replica.
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(|| {
            for cancel in [false, true] {
                let descriptor = create_nqueens_descriptor();
                let solution = NQueensSolution::uninitialized(1);
                let mut scope = SolverScope::new(forkable_director!(solution, &descriptor))
                    .with_seed(7)
                    .with_terminate(Some(&STOP));
                scope.inphase_move_count_limit = Some(1);
                scope.enable_candidate_trace(trace_header(), 2);
                scope.start_solving();
                let mut pool = EvaluatorPool::new(2);
                if cancel {
                    AFTER_OUTPUT.set(Some(|index| {
                        assert_eq!(index, 0);
                        STOP.store(true, SeqCst);
                    }));
                }
                solve_local_search_with_evaluator(
                    &mut Source::<SERIAL> { scan_suffix: false },
                    &mut (),
                    &mut HillClimbingAcceptor::new(),
                    &mut AcceptedCountForager::new(1, false),
                    Some(1),
                    &mut pool,
                    &mut scope,
                );
                assert_eq!(STOP.load(SeqCst), cancel);
                let commits = u64::from(!cancel);
                let stats = scope.stats();
                assert_eq!(stats.moves_evaluated(), 1);
                assert_eq!(stats.moves_applied(), commits);
                let trace = stats.snapshot().candidate_trace.unwrap();
                let report = &trace.choices[0];
                assert_eq!(report.commits, commits);
                let lanes = &report.nodes[0];
                let winner = lanes.iter().find(|lane| lane.accepted == 1).unwrap();
                assert_eq!(winner.committed, commits);
                assert_eq!(winner.direct_gain, 4 * u128::from(commits));
                assert_eq!(pool.replicas().count(), 1);
                for d in std::iter::once(scope.score_director()).chain(pool.replicas()) {
                    assert_eq!(d.working_solution().queens[0].row, (!cancel).then_some(0));
                }
            }
        });
}

type Outcome = (WorkReport, TurnTrace, Vec<Option<i64>>);

fn run<const FIRST: usize>(scan_suffix: bool) -> Outcome {
    let descriptor = create_nqueens_descriptor();
    // Every assignment improves on an unassigned queen, including the unseen suffix.
    let solution = NQueensSolution::uninitialized(2 * STEPS);
    let mut scope = SolverScope::new(forkable_director!(solution, &descriptor)).with_seed(7);
    scope.enable_candidate_trace(trace_header(), 2 * STEPS);
    scope.start_solving();
    TURN_TRACE.set(Some(TurnTrace::default()));
    solve_local_search_with_resources(
        &mut Source::<FIRST> { scan_suffix },
        &mut (),
        &mut HillClimbingAcceptor::new(),
        &mut AcceptedCountForager::new(1, false),
        Some(STEPS as u64),
        fixed(if FIRST == SERIAL { 1 } else { 2 }),
        &mut scope,
    );
    let turns = TURN_TRACE.take().unwrap();
    let mut report = scope
        .stats()
        .snapshot()
        .candidate_trace
        .unwrap()
        .choices
        .remove(0);
    let lanes = &mut report.nodes[0];
    let suffix = if FIRST == SERIAL { 0 } else { STEPS as u64 };
    if FIRST != SERIAL {
        let outputs = std::mem::take(&mut *OUTPUTS.lock().unwrap());
        let order = if FIRST == 0 { [0, 1] } else { [1, 0] };
        assert_eq!(outputs, order.repeat(STEPS));
        assert!(lanes[0].speculative > 0);
        assert_eq!(
            lanes[0].speculative_work.probes,
            u128::from(lanes[0].speculative) * if scan_suffix { 11 } else { 1 }
        );
    }
    assert_eq!(lanes.iter().map(|l| l.speculative).sum::<u64>(), suffix);
    assert_eq!(
        lanes
            .iter()
            .map(|l| l.speculative_work.scores)
            .sum::<u128>(),
        u128::from(suffix)
    );
    for lane in lanes {
        lane.speculative = 0;
        lane.speculative_work = Default::default();
    }
    let rows = scope
        .working_solution()
        .queens
        .iter()
        .map(|q| q.row)
        .collect();
    (report, turns, rows)
}

#[test]
fn reversed_speculative_completion_preserves_next_adaptive_turns() {
    let serial = run::<SERIAL>(false);
    assert_eq!(serial.0.commits, STEPS as u64);
    assert_eq!(serial.0.consumed.len(), STEPS);
    assert!(serial.0.updates[0].1[0] > serial.0.updates[0].1[1]);
    assert!(!serial.1.debts.is_empty());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    for parallel in [
        pool.install(|| run::<0>(false)),
        pool.install(|| run::<1>(false)),
        pool.install(|| run::<1>(true)),
    ] {
        assert_eq!(parallel.0.updates, serial.0.updates);
        assert_eq!(parallel.0.shares, serial.0.shares);
        assert_eq!(parallel, serial);
    }
}
