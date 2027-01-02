use super::super::ListCheapestInsertionPhase;
use super::*;
use crate::builder::context::bind_runtime_list_source;
use solverforge_core::score::SoftScore;

const COUNT: usize = GENERATION_POLL_INTERVAL * 2 + 1;

#[test]
fn downstream_ties_preserve_frozen_order_across_poll_boundaries() {
    let elements: Vec<_> = (0..COUNT).rev().collect();
    let durations: Vec<_> = (0..COUNT).map(|i| i % 3).collect();
    let mut polls = 0;
    let order = rank_downstream(&elements, &durations, || {
        polls += 1;
        false
    })
    .unwrap();
    let mut expected = elements;
    expected.sort_by_key(|&source| Reverse(durations[COUNT - 1 - source]));
    assert_eq!(order, expected);
    let batches = COUNT.div_ceil(GENERATION_POLL_INTERVAL);
    let mut ordinals: Vec<_> = (0..COUNT).collect();
    let mut sort_polls = 0;
    sort_observed(
        &mut ordinals,
        |&a, &b| (Reverse(durations[a]), a).cmp(&(Reverse(durations[b]), b)),
        || {
            sort_polls += 1;
            false
        },
    )
    .unwrap();
    assert!(sort_polls > 0);
    assert_eq!(polls, batches + sort_polls + batches + 1);
}

#[derive(Clone, Default)]
struct Plan(Option<SoftScore>);

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.0
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.0 = score;
    }
}

type Access = ListCheapestInsertionPhase<Plan, usize>;

#[derive(Default)]
struct Observer {
    plan: Plan,
    polls: Cell<usize>,
    stop_at: usize,
    settled: usize,
    trials: usize,
    finished: usize,
}

impl CheapestInsertionObserver<Plan, Access> for Observer {
    type Trial = ();
    fn solution(&self) -> &Plan {
        &self.plan
    }
    fn owner_is_pinned(&self, _: usize, _: usize) -> bool {
        false
    }
    fn setup_should_stop(&self) -> bool {
        self.polls.set(self.polls.get() + 1);
        self.polls.get() == self.stop_at
    }
    fn should_interrupt_construction(&mut self) -> bool {
        self.settled += 1;
        false
    }
    fn evaluate_insertion(
        &mut self,
        _: &Access,
        element: usize,
        _: CheapestInsertionTrial,
    ) -> (Option<SoftScore>, Option<()>, usize) {
        self.trials += 1;
        (None, None, element)
    }
    fn discard_trial(&mut self, _: ()) {
        unreachable!()
    }
    fn select_trial(&mut self, _: ()) {
        unreachable!()
    }
    fn commit_insertion(
        &mut self,
        _: &Access,
        _: usize,
        _: usize,
        _: usize,
        _: SoftScore,
        _: Option<()>,
    ) {
        unreachable!()
    }
    fn finish_construction(&mut self) {
        self.finished += 1;
    }
    fn finish_without_work(&mut self) {
        unreachable!()
    }
}

#[test]
fn cheapest_settles_cancellation_from_the_last_invalid_owner_without_a_trial() {
    use super::super::super::regret::ListRegretInsertionPhase;
    use super::super::PhaseCheapestInsertionObserver;
    use crate::phase::construction::run_construction_phase;
    use crate::scope::{SolverScope, StepControlPolicy};
    use solverforge_core::domain::SolutionDescriptor;
    use solverforge_scoring::ScoreDirector;
    use std::any::TypeId;
    use std::sync::atomic::{AtomicBool, Ordering};

    static CANCEL: AtomicBool = AtomicBool::new(false);
    // Use the shared scored-list adapter that exposes an owner hook.
    let access = ListRegretInsertionPhase::<Plan, usize>::new(
        |_| 1,
        |_| Vec::new(),
        |_| 1,
        |_, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, index| index,
        |_, &element| element,
        0,
    )
    .with_element_owner_fn(Some(|_, _| {
        CANCEL.store(true, Ordering::SeqCst);
        Some(1)
    }));
    let plan = Plan::default();
    let (mut source, entries) = bind_runtime_list_source(&access, &plan)
        .unwrap()
        .into_parts();
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
    let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
    scope.start_solving();
    run_construction_phase(&mut scope, 0, "Cheapest", |phase| {
        let mut observer =
            PhaseCheapestInsertionObserver::new(phase, StepControlPolicy::ObserveConfigLimits);
        run_cheapest(&access, &mut source, &entries, &mut observer);
    });
    assert_eq!(
        scope.terminal_reason(),
        crate::SolverTerminalReason::Cancelled
    );
    assert_eq!(scope.stats().moves_evaluated(), 0);
    assert_eq!(scope.stats().moves_applied(), 0);
    assert_eq!(*source.element(0), 0);
}

#[test]
fn one_shot_stop_at_each_setup_poll_settles_once_before_any_trial() {
    let access = Access::new(
        |_| COUNT,
        |_| Vec::new(),
        |_| 1,
        |_, _| 0,
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, index| index,
        |_, &element| element,
        0,
    )
    .with_precedence_hooks(Some(|_, &element| element % 3), Some(|_, _, _| {}));
    let (mut source, entries) = bind_runtime_list_source(&access, &Plan::default())
        .unwrap()
        .into_parts();
    let mut baseline = Observer::default();
    run_cheapest(&access, &mut source, &entries, &mut baseline);
    assert_eq!(baseline.trials, COUNT);
    for stop_at in 1..=baseline.polls.get() {
        let mut observer = Observer {
            stop_at,
            ..Default::default()
        };
        run_cheapest(&access, &mut source, &entries, &mut observer);
        assert_eq!(observer.polls.get(), stop_at);
        assert_eq!(observer.trials, 0);
        assert_eq!(observer.settled, 1);
        assert_eq!(observer.finished, 1);
        for &index in &entries {
            assert_eq!(*source.element(index), index);
        }
    }
}
