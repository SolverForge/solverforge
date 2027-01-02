mod lifecycle;

use super::*;
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::ResourceMoveCursor;
use crate::manager::SolverRuntime;
use crate::phase::localsearch::phase::candidates::CandidateLoopState;
use crate::scope::StepScope;
use crate::stats::choice::{Ledger, Observe, Trial, TurnTrace, WorkReport, TURN_TRACE};

struct Interrupt<'a> {
    cancel: &'a AtomicBool,
    after: usize,
    yield_on_stop: bool,
    inside_child: bool,
    pulls: usize,
    scheduler: UnionScheduler<'static>,
}

impl ResourceMoveCursor<TestSolution, NoopMove, ()> for Interrupt<'_> {
    type View<'v>
        = MoveCandidateRef<'v, TestSolution, NoopMove>
    where
        Self: 'v,
        NoopMove: 'v;

    fn next_candidate_with_resources<D: Director<TestSolution>>(
        &mut self,
        _: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        unreachable!()
    }

    fn pull_observed<D: Director<TestSolution>>(
        &mut self,
        _: &mut D,
        _: &mut (),
        work: &mut impl Observe,
    ) -> Option<CandidateId> {
        let index = self.pulls;
        assert!(index <= self.after, "another pull after cancellation");
        self.pulls += 1;
        let yielded = index < self.after || self.yield_on_stop;
        let candidate = self.scheduler.next_observed(2, 0, work, |_, scan| {
            scan.meter().unwrap().probes += 1;
            if self.inside_child && index == self.after {
                self.cancel.store(true, Ordering::SeqCst);
                assert!(scan.stopped());
            }
            yielded.then(|| CandidateId::new(index))
        });
        if index == self.after {
            self.cancel.store(true, Ordering::SeqCst);
            assert!(work.stopped());
        }
        candidate.map(|(_, id)| id)
    }

    fn candidate(&self, _: CandidateId) -> Option<MoveCandidateRef<'_, TestSolution, NoopMove>> {
        Some(MoveCandidateRef::Borrowed(&NoopMove))
    }

    fn take_candidate(&mut self, _: CandidateId) -> NoopMove {
        unreachable!()
    }

    fn apply_owned_candidate<D: Director<TestSolution>>(&mut self, _: CandidateId, _: &mut D) {
        unreachable!()
    }

    fn release_candidate(&mut self, _: CandidateId) -> bool {
        true
    }

    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

fn observed_union() -> (Ledger, UnionScheduler<'static>) {
    let mut ledger = Ledger::new(vec![vec![0, 0]], 4);
    ledger.protect_effects = true;
    let mut scheduler = UnionScheduler::new(
        2,
        solverforge_config::UnionSelectionOrder::StratifiedRandom,
        MoveStreamContext::new(0, 7, None),
        vec![1, 1],
    );
    scheduler.activate(0, &mut ledger);
    (ledger, scheduler)
}

fn interrupt(
    evaluator: impl StepEvaluator<TestSolution, ScoreFieldDirector, NoopMove>,
    after: usize,
    yield_on_stop: bool,
) -> (WorkReport, Option<usize>) {
    interrupt_at(evaluator, after, yield_on_stop, false)
}

fn interrupt_at(
    mut evaluator: impl StepEvaluator<TestSolution, ScoreFieldDirector, NoopMove>,
    after: usize,
    yield_on_stop: bool,
    inside_child: bool,
) -> (WorkReport, Option<usize>) {
    let cancel = AtomicBool::new(false);
    let mut scope = SolverScope::new(ScoreFieldDirector::new()).with_terminate(Some(&cancel));
    scope.start_solving();
    let mut phase = PhaseScope::with_phase_type(&mut scope, 0, "Local Search");
    evaluator.step_started(phase.solver_scope());
    let (mut ledger, scheduler) = observed_union();
    let state = evaluator.evaluate_candidates(
        &mut Interrupt {
            cancel: &cancel,
            after,
            yield_on_stop,
            inside_child,
            pulls: 0,
            scheduler,
        },
        &mut (),
        &mut StepScope::new(&mut phase),
        SoftScore::ZERO,
        &mut HillClimbingAcceptor::new(),
        &mut AcceptedCountForager::new(1, false),
        false,
        CandidateLoopState::new(false),
        &mut ledger,
    );
    assert!(state.interrupted);
    assert_eq!((state.evaluated_moves, state.accepted_moves), (0, 0));
    ledger.start_step();
    let next = ledger.policies[0].as_mut().unwrap().reserve();
    (ledger.into_report(), next)
}

#[test]
fn interrupted_child_pays_probes_without_pulling_siblings() {
    let serial = interrupt_at(SequentialEvaluator, 0, false, true);
    assert_eq!(serial.0.consumed.len(), 1);
    let child = serial.0.consumed[0].1;
    let lane = &serial.0.nodes[0][child];
    assert_eq!(
        (lane.attempts, lane.work.probes, lane.direct_gain),
        (1, 1, 0)
    );
    for width in [2, 4] {
        assert_eq!(
            interrupt_at(EvaluatorPool::new(width), 0, false, true),
            serial
        );
    }
}

#[test]
fn interrupted_first_pull_pays_work_without_reward() {
    for yielded in [false, true] {
        let serial = interrupt(SequentialEvaluator, 0, yielded);
        assert_eq!(serial.0.consumed.len(), if yielded { 1 } else { 2 });
        for &(node, child, attempts, produced, trial) in &serial.0.consumed {
            assert_eq!(
                (node, attempts, produced, trial),
                (0, 1, yielded, Trial::Unscored)
            );
            let lane = &serial.0.nodes[node][child];
            assert_eq!(
                (lane.work.probes, lane.direct_gain, lane.speculative),
                (1, 0, 0)
            );
            assert_eq!(lane.failed, u64::from(!yielded));
        }
        for width in [2, 4] {
            assert_eq!(interrupt(EvaluatorPool::new(width), 0, yielded), serial);
        }
    }
}

#[test]
fn interrupted_prefetch_only_settles_requested_turn() {
    let serial = interrupt(SequentialEvaluator, 0, true);
    let requested = serial.0.consumed[0].1;
    // The last stop falls on the final slot of a full window.
    for after in 1..4 {
        for yielded in [false, true] {
            let (report, next) = interrupt(EvaluatorPool::new(4), after, yielded);
            assert_eq!(report.consumed, serial.0.consumed);
            assert_eq!(next, serial.1);
            // Equal lanes alternate after the requested turn. A stopped pull
            // without a candidate tries each lane once.
            let (pulled, failed) = if yielded { (after, 0) } else { (after - 1, 1) };
            for (lane, attempts, prefetched) in [
                (requested, 1_u64, pulled / 2 + failed),
                (1 - requested, 0, pulled.div_ceil(2) + failed),
            ] {
                let row = &report.nodes[0][lane];
                assert_eq!(
                    (row.attempts, row.work.probes),
                    (attempts, u128::from(attempts))
                );
                assert_eq!(row.speculative, prefetched as u64);
                assert_eq!(row.speculative_work.probes, prefetched as u128);
                assert_eq!((row.evaluated, row.direct_gain), (0, 0));
            }
        }
    }
}

#[derive(Debug)]
struct PauseOnDecision(SolverRuntime<TestSolution>);

impl Acceptor<TestSolution> for PauseOnDecision {
    fn is_accepted(
        &mut self,
        _: &SoftScore,
        _: &SoftScore,
        _: Option<&crate::heuristic::r#move::MoveTabuSignature>,
    ) -> bool {
        assert!(!self.0.is_pause_requested());
        self.0.request_pause_for_test();
        false
    }
}

fn pause_after_first_decision(
    mut evaluator: impl StepEvaluator<TestSolution, ScoreFieldDirector, NoopMove>,
) -> (WorkReport, TurnTrace, usize) {
    let runtime = SolverRuntime::detached();
    let mut scope = SolverScope::new(ScoreFieldDirector::new()).with_runtime(Some(runtime));
    scope.start_solving();
    let mut phase = PhaseScope::with_phase_type(&mut scope, 0, "Local Search");
    evaluator.step_started(phase.solver_scope());
    let (mut ledger, scheduler) = observed_union();
    let state = evaluator.evaluate_candidates(
        &mut Interrupt {
            cancel: &AtomicBool::new(false),
            after: usize::MAX,
            yield_on_stop: false,
            inside_child: false,
            pulls: 0,
            scheduler,
        },
        &mut (),
        &mut StepScope::new(&mut phase),
        SoftScore::ZERO,
        &mut PauseOnDecision(runtime),
        &mut AcceptedCountForager::new(1, false),
        false,
        CandidateLoopState::new(false),
        &mut ledger,
    );
    assert!(runtime.is_pause_requested() && state.interrupted);
    assert_eq!((state.evaluated_moves, state.accepted_moves), (1, 0));
    TURN_TRACE.set(Some(TurnTrace::default()));
    ledger.start_step();
    let turns = TURN_TRACE.take().unwrap();
    let next = ledger.policies[0].as_mut().unwrap().reserve().unwrap();
    (ledger.into_report(), turns, next)
}

#[test]
fn pause_between_decisions_consumes_the_requested_turn_before_restart() {
    let (serial, debt, next) = pause_after_first_decision(SequentialEvaluator);
    let first = serial.consumed[0].1;
    assert_eq!(
        serial.consumed,
        [
            (0, first, 1, true, Trial::Reject),
            (0, 1 - first, 1, true, Trial::Unscored),
        ]
    );
    assert_eq!(debt.debts.len(), 1);
    assert_eq!(next, first);
    for width in [2, 4] {
        let (parallel, resumed, turn) = pause_after_first_decision(EvaluatorPool::new(width));
        assert_eq!(parallel.consumed, serial.consumed);
        assert_eq!(resumed, debt);
        assert_eq!(turn, next);
        for (i, row) in parallel.nodes[0].iter().enumerate() {
            assert_eq!((row.attempts, row.work.probes), (1, 1));
            assert_eq!(row.work, serial.nodes[0][i].work);
            assert_eq!(row.evaluated, u64::from(i == first));
            assert_eq!(row.direct_gain, 0);
            let suffix = (width / 2 - 1) as u64;
            assert_eq!(row.speculative, suffix);
            assert_eq!(row.speculative_work.probes, u128::from(suffix));
            let trials = u128::from(suffix) + u128::from(i != first);
            assert_eq!(row.speculative_work.scores, trials);
            assert_eq!(row.speculative_work.undos, trials);
        }
    }
}
