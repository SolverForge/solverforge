use super::*;
use crate::list_groups::JointBounds;
use crate::scope::{SolverScope, StepControlPolicy};
use solverforge_core::domain::SolutionDescriptor;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

enum Kernel {
    Regret,
    Cheapest,
    RoundRobin,
}

fn construct(
    kernel: Kernel,
    count: usize,
    owner: fn(&KeyedPlan, &KeyedPayload) -> Option<usize>,
    steps: Option<u64>,
) -> (Vec<Vec<usize>>, Vec<usize>) {
    let _guard = SOURCE_KEY_TEST_LOCK.lock().unwrap();
    let fixture = ListFixture::from_static(keyed_variable().with_element_owner_fn(Some(owner)), 0);
    let slot = fixture.access();
    let plan = KeyedPlan {
        score: None,
        elements: (0..count).map(KeyedPayload::new).collect(),
        routes: vec![vec![], vec![]],
    };
    let (mut source, pending) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
    let descriptor = SolutionDescriptor::new("KeyedPlan", TypeId::of::<KeyedPlan>());
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    scope.inphase_step_count_limit = steps;
    let control = StepControlPolicy::ObserveConfigLimits;
    match kernel {
        Kernel::Regret => super::super::execute_runtime_list_regret_insertion(
            &slot,
            &mut source,
            &pending,
            JointBounds::default(),
            control,
            &mut scope,
        ),
        Kernel::Cheapest => super::super::execute_runtime_list_cheapest_insertion(
            &slot,
            &mut source,
            &pending,
            JointBounds::default(),
            control,
            &mut scope,
        ),
        Kernel::RoundRobin => super::super::execute_runtime_list_round_robin(
            &slot,
            &mut source,
            &pending,
            control,
            &mut scope,
        ),
    }
    .unwrap();
    let plan = scope.working_solution();
    let remaining = unassigned_from_current_assignment(&slot, &source, plan).unwrap();
    let routes = plan
        .routes
        .iter()
        .map(|route| route.iter().map(|value| value.key).collect())
        .collect();
    (routes, remaining)
}

#[test]
fn grouped_admission_stops_inside_an_assigned_list_before_trial() {
    use std::sync::atomic::AtomicBool;

    static CANCEL: AtomicBool = AtomicBool::new(false);
    static READS: AtomicUsize = AtomicUsize::new(0);
    let _guard = SOURCE_KEY_TEST_LOCK.lock().unwrap();
    let mut variable = keyed_variable().with_element_group_fn(Some(|_, value, members| {
        if value.key >= 256 {
            members.extend([KeyedPayload::new(256), KeyedPayload::new(257)]);
        }
    }));
    variable.list_get = |plan, entity, position| {
        if READS.fetch_add(1, Ordering::SeqCst) == 7 {
            CANCEL.store(true, Ordering::SeqCst);
        }
        keyed_list_get(plan, entity, position)
    };
    let fixture = ListFixture::from_static(variable, 0);
    let slot = fixture.access();
    for regret in [false, true] {
        let plan = KeyedPlan {
            score: None,
            elements: (0..258).map(KeyedPayload::new).collect(),
            routes: vec![(0..256).map(KeyedPayload::new).collect()],
        };
        let (mut source, pending) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
        assert_eq!(pending, [256, 257]);
        let descriptor = SolutionDescriptor::new("KeyedPlan", TypeId::of::<KeyedPlan>());
        let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
        CANCEL.store(false, Ordering::SeqCst);
        READS.store(0, Ordering::SeqCst);
        let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
        scope.start_solving();
        let scores = scope.stats().score_calculations();
        let control = StepControlPolicy::ObserveConfigLimits;
        let bounds = JointBounds::default();
        if regret {
            super::super::execute_runtime_list_regret_insertion(
                &slot,
                &mut source,
                &pending,
                bounds,
                control,
                &mut scope,
            )
        } else {
            super::super::execute_runtime_list_cheapest_insertion(
                &slot,
                &mut source,
                &pending,
                bounds,
                control,
                &mut scope,
            )
        }
        .unwrap();
        assert_eq!(READS.load(Ordering::SeqCst), 8);
        assert_eq!(
            scope.terminal_reason(),
            crate::SolverTerminalReason::Cancelled
        );
        assert_eq!(scope.stats().score_calculations(), scores);
        let plan = scope.working_solution();
        assert!(plan.routes[0].iter().map(|v| v.key).eq(0..256));
        assert_eq!(
            unassigned_from_current_assignment(&slot, &source, plan).unwrap(),
            pending
        );
    }
}

#[test]
fn singleton_loses_urgency_when_its_owner_gains_a_second_position() {
    // All three start as singletons. After 0 commits, 1 has two equal
    // placements. A stale singleton would beat 2 on declaration order.
    let result = construct(
        Kernel::Regret,
        3,
        |_, v| Some(usize::from(v.key == 2)),
        Some(2),
    );
    assert_eq!(result, (vec![vec![0], vec![2]], vec![1]));
}

fn late_domain(kernel: Kernel) {
    // Owner 2 is out of range. Only source 0 gains support after 1 commits;
    // source 2 must stay pending even after all other work is exhausted.
    let result = construct(
        kernel,
        3,
        |plan, v| match v.key {
            0 if plan.routes[0].iter().any(|entry| entry.key == 1) => Some(1),
            1 => Some(0),
            _ => Some(2),
        },
        None,
    );
    assert_eq!(result, (vec![vec![1], vec![0]], vec![2]));
}

#[test]
fn regret_late_domain_opens_after_commit() {
    late_domain(Kernel::Regret);
}

#[test]
fn cheapest_late_domain_opens_after_commit() {
    late_domain(Kernel::Cheapest);
}

#[test]
fn round_robin_late_domain_opens_after_commit() {
    late_domain(Kernel::RoundRobin);
}

#[test]
fn successful_retry_restores_priority_to_earlier_blocked_sources() {
    for kernel in [Kernel::Cheapest, Kernel::RoundRobin] {
        // After 3, only 1 opens. Its commit enables both 0 and 2. Source
        // 0 already failed a retry, but must still precede 2 and fresh 4.
        let (routes, remaining) = construct(
            kernel,
            5,
            |plan, v| {
                let placed = plan.routes[0].len();
                let eligible = match v.key {
                    0 | 2 => placed >= 2,
                    1 => placed >= 1,
                    _ => true,
                };
                Some(if eligible { 0 } else { 2 })
            },
            Some(3),
        );
        assert_eq!(remaining, [2, 4]);
        assert_eq!(routes[0].len(), 3);
    }
}

fn changed_owner(count: usize) {
    let (routes, remaining) = construct(
        Kernel::Regret,
        count,
        |plan, v| Some(usize::from(v.key == 1 && !plan.routes[0].is_empty())),
        Some(2),
    );
    assert_eq!(routes, [vec![0], vec![1]]);
    assert!(remaining.into_iter().eq(2..count));
}

#[test]
fn oversized_regret_best_insertion_rechecks_owner_after_commit() {
    changed_owner(46);
}

#[test]
fn oversized_regret_append_rechecks_owner_after_commit() {
    changed_owner(253);
}
