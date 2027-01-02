use super::super::super::{
    round_robin::RoundRobinAccess, run_cheapest, run_cheapest_grouped, run_round_robin,
    PhaseCheapestInsertionObserver, ScoredListConstructionAccess,
};
use super::*;
use crate::builder::context::{ListSourceAccess, RuntimeListSourceIndex};
use crate::list_groups::{JointBounds, ListElementGroups, ListGroupPlacement};
use crate::list_placement::OwnerRestriction;
use crate::phase::construction::run_construction_phase;
use crate::scope::StepControlPolicy;
use std::cell::Cell;

thread_local! {
    static CLONES: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
    static CANCEL_ON_UNDO: std::sync::atomic::AtomicBool = const { std::sync::atomic::AtomicBool::new(false) };
    static IN_SNAPSHOT: Cell<bool> = const { Cell::new(false) };
}

struct Payload(Box<usize>);
impl Clone for Payload {
    fn clone(&self) -> Self {
        if !IN_SNAPSHOT.get() {
            CLONES.with_borrow_mut(|counts| counts[*self.0] += 1);
        }
        Self(self.0.clone())
    }
}

#[derive(Default)]
struct Route {
    items: Vec<Payload>,
    score: Option<SoftScore>,
}
impl Clone for Route {
    fn clone(&self) -> Self {
        IN_SNAPSHOT.set(true);
        let items = self.items.clone();
        IN_SNAPSHOT.set(false);
        Self {
            items,
            score: self.score,
        }
    }
}
impl PlanningSolution for Route {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

struct Access {
    count: usize,
    frontier: bool,
}
impl ListSourceAccess<Route> for Access {
    type Element = Payload;
    fn element_count(&self, _: &Route) -> usize {
        self.count
    }
    fn index_to_element(&self, _: &Route, index: usize) -> Option<Payload> {
        Some(Payload(Box::new(index)))
    }
    fn element_source_key(&self, _: &Route, item: &Payload) -> usize {
        *item.0
    }
    fn assigned_elements(&self, plan: &Route) -> Vec<Payload> {
        assert!(plan.items.is_empty());
        Vec::new()
    }
}
impl ScoredListConstructionAccess<Route> for Access {
    type Element = Payload;
    fn descriptor_index(&self) -> usize {
        0
    }
    fn entity_count(&self, _: &Route) -> usize {
        1
    }
    fn list_len(&self, s: &Route, _: usize) -> usize {
        s.items.len()
    }
    fn insert_element(&self, s: &mut Route, _: usize, i: usize, p: Payload) {
        s.items.insert(i, p);
    }
    fn remove_element(&self, s: &mut Route, _: usize, i: usize) -> Option<Payload> {
        CANCEL_ON_UNDO.with(|flag| flag.store(true, std::sync::atomic::Ordering::SeqCst));
        Some(s.items.remove(i))
    }
    fn owner_restriction(&self, _: &Route, _: usize, _: &Payload) -> OwnerRestriction {
        OwnerRestriction::Fixed(0)
    }
    fn construction_order_key(&self, _: &Route, _: &Payload) -> i64 {
        0
    }
    fn precedence_duration(&self, _: &Route, _: &Payload) -> Option<usize> {
        self.frontier.then_some(1)
    }
    fn extend_precedence_successor_source_indices(
        &self,
        _: &Route,
        _: &Payload,
        _: &RuntimeListSourceIndex<Payload>,
        _: &mut Vec<usize>,
    ) -> bool {
        self.frontier
    }
}
impl RoundRobinAccess<Route> for Access {
    type Element = Payload;
    fn descriptor_index(&self) -> usize {
        0
    }
    fn entity_count(&self, _: &Route) -> usize {
        1
    }
    fn construction_order_key(&self, _: &Route, _: &Payload) -> i64 {
        0
    }
    fn owner_restriction(&self, _: &Route, _: usize, _: &Payload) -> OwnerRestriction {
        OwnerRestriction::Fixed(0)
    }
    fn append_element(&self, s: &mut Route, _: usize, p: Payload) {
        s.items.push(p);
    }
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    Regret,
    Grouped,
    Frontier,
    Best,
    Append,
    PrecedenceAppend,
    GroupedCheapest,
    Cheapest,
    RoundRobin,
}

#[test]
fn final_list_trial_cancellation_returns_every_source_without_committing() {
    use Mode::*;
    for mode in [Cheapest, GroupedCheapest, Grouped] {
        CANCEL_ON_UNDO.with(|flag| {
            flag.store(false, std::sync::atomic::Ordering::SeqCst);
            let count = if matches!(mode, Cheapest) { 1 } else { 2 };
            let access = Access {
                count,
                frontier: false,
            };
            CLONES.replace(vec![0; count]);
            let plan = Route::default();
            let (mut source, indices) = bind_runtime_list_source(&access, &plan)
                .unwrap()
                .into_parts();
            let original: Vec<_> = indices
                .iter()
                .map(|&i| std::ptr::from_ref(source.element(i).0.as_ref()))
                .collect();
            let descriptor = SolutionDescriptor::new("Route", TypeId::of::<Route>());
            let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
            let mut scope = SolverScope::new(director).with_terminate(Some(flag));
            scope.start_solving();
            scope.inphase_move_count_limit = Some(1);
            let policy = StepControlPolicy::ObserveConfigLimits;
            if matches!(mode, Cheapest) {
                run_construction_phase(&mut scope, 0, "Cheapest", |phase| {
                    run_cheapest(
                        &access,
                        &mut source,
                        &indices,
                        &mut PhaseCheapestInsertionObserver::new(phase, policy),
                    );
                });
            } else {
                let groups =
                    ListElementGroups::from_hook(count, Some, |i| *i, |_, out| out.extend([0, 1]));
                let placement = ListGroupPlacement::locate(&groups, 1, |_| 0, |_, _| None);
                let run = if matches!(mode, Grouped) {
                    run_regret_grouped
                } else {
                    run_cheapest_grouped
                };
                run(
                    &access,
                    &mut source,
                    &indices,
                    &groups,
                    &placement,
                    JointBounds::default(),
                    policy,
                    &mut scope,
                );
            }
            assert_eq!(scope.stats().moves_evaluated(), 1, "{mode:?}");
            assert_eq!(scope.stats().moves_applied(), 0, "{mode:?}");
            assert_eq!(
                scope.terminal_reason(),
                crate::SolverTerminalReason::Cancelled
            );
            assert!(scope.working_solution().items.is_empty());
            for i in indices {
                assert_eq!(
                    std::ptr::from_ref(source.element(i).0.as_ref()),
                    original[i]
                );
            }
        });
    }
}

#[test]
fn no_payload_reclones_across_trials_losing_rounds_or_commit() {
    use Mode::*;
    for mode in [
        Regret,
        Grouped,
        Frontier,
        Best,
        Append,
        PrecedenceAppend,
        Cheapest,
        GroupedCheapest,
        RoundRobin,
    ] {
        check_ownership(mode, None);
    }
}

#[test]
fn interrupted_regret_restores_every_uncommitted_payload() {
    use Mode::*;
    for mode in [Regret, Grouped, Frontier, Best, Append, PrecedenceAppend] {
        check_ownership(mode, Some(2));
    }
}

fn check_ownership(mode: Mode, move_limit: Option<u64>) {
    use Mode::*;
    let count = match mode {
        Frontier | Best => 47,
        Append | PrecedenceAppend => 300,
        _ => 6,
    };
    let access = Access {
        count,
        frontier: matches!(mode, Frontier | PrecedenceAppend),
    };
    CLONES.replace(vec![0; count]);
    let plan = Route::default();
    let (mut source, indices) = bind_runtime_list_source(&access, &plan)
        .unwrap()
        .into_parts();
    let original = indices
        .iter()
        .map(|&i| std::ptr::from_ref(source.element(i).0.as_ref()))
        .collect::<Vec<_>>();
    let descriptor = SolutionDescriptor::new("Route", TypeId::of::<Route>());
    let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    scope.inphase_move_count_limit = move_limit;
    let policy = StepControlPolicy::ObserveConfigLimits;
    match mode {
        Grouped | GroupedCheapest => {
            let groups = ListElementGroups::from_hook(
                count,
                Some,
                |i| *i,
                |i, out| out.extend([i & !1, i | 1]),
            );
            let placement = ListGroupPlacement::locate(&groups, 1, |_| 0, |_, _| None);
            let run = if matches!(mode, Grouped) {
                run_regret_grouped
            } else {
                run_cheapest_grouped
            };
            run(
                &access,
                &mut source,
                &indices,
                &groups,
                &placement,
                JointBounds::default(),
                policy,
                &mut scope,
            );
        }
        Cheapest => run_construction_phase(&mut scope, 0, "Cheapest", |phase| {
            run_cheapest(
                &access,
                &mut source,
                &indices,
                &mut PhaseCheapestInsertionObserver::new(phase, policy),
            );
        }),
        RoundRobin => run_round_robin(&access, &mut source, &indices, policy, &mut scope),
        _ => run_regret(&access, &mut source, &indices, policy, &mut scope),
    }
    let placed = scope
        .working_solution()
        .items
        .iter()
        .map(|p| *p.0)
        .collect::<Vec<_>>();
    for item in &scope.working_solution().items {
        assert_eq!(
            std::ptr::from_ref(item.0.as_ref()),
            original[*item.0],
            "{mode:?}"
        );
    }
    if let Some(limit) = move_limit {
        assert_eq!(scope.stats().moves_evaluated(), limit, "{mode:?}");
        assert!(placed.len() < count);
        for i in indices.into_iter().filter(|i| !placed.contains(i)) {
            let item = source.element(i);
            assert_eq!(*item.0, i, "{mode:?}");
            assert_eq!(std::ptr::from_ref(item.0.as_ref()), original[i], "{mode:?}");
        }
    } else {
        let expected = match mode {
            Frontier | Append | PrecedenceAppend | RoundRobin => (0..count).collect::<Vec<_>>(),
            Grouped | GroupedCheapest => vec![4, 5, 2, 3, 0, 1],
            _ => (0..count).rev().collect(),
        };
        assert_eq!(placed, expected, "{mode:?}");
    }
    CLONES.with_borrow(|counts| {
        for (source, &copies) in counts.iter().enumerate() {
            assert_eq!(copies, 0, "{mode:?} source {source} cloned {copies} times");
        }
    });
}
