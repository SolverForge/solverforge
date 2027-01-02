use super::*;
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::ResourceMoveCursor;
use crate::phase::localsearch::phase::candidates::CandidateLoopState;
use crate::scope::StepScope;
use crate::stats::choice::{Ledger, Observe, Trial, WorkReport};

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
    let mut ledger = Ledger::new(vec![vec![0, 0]], 4);
    ledger.protect_effects = true;
    let mut scheduler = UnionScheduler::new(
        2,
        solverforge_config::UnionSelectionOrder::StratifiedRandom,
        MoveStreamContext::new(0, 7, None),
        vec![1, 1],
    );
    scheduler.activate(0, &mut ledger);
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
