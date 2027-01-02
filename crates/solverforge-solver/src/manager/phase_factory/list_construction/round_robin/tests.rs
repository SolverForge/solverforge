use std::any::TypeId;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use solverforge_core::domain::{
    EntityCollectionExtractor, EntityDescriptor, PlanningSolution, SolutionDescriptor,
};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;

use super::*;
use crate::builder::context::list::usize_element_source_key;
use crate::manager::SolverTerminalReason;
use crate::phase::Phase;
use crate::scope::{SolverProgressKind, SolverProgressRef, SolverScope};

#[derive(Clone)]
struct Plan {
    elements: Vec<usize>,
    routes: Vec<Vec<usize>>,
    /// A route holding this element is pinned.
    pinned_element: Option<usize>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }

    const HAS_PINNED_ENTITIES: bool = true;

    fn is_entity_pinned(&self, descriptor_index: usize, entity_index: usize) -> bool {
        descriptor_index == 0
            && self.pinned_element.is_some_and(|element| {
                self.routes
                    .get(entity_index)
                    .is_some_and(|route| route.contains(&element))
            })
    }
}

thread_local! {
    static ASSIGNMENT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn phase() -> ListConstructionPhase<Plan, usize> {
    ListConstructionPhase::<Plan, usize>::new(
        |plan| plan.elements.len(),
        |plan| {
            ASSIGNMENT_READS.set(ASSIGNMENT_READS.get() + 1);
            plan.routes.iter().flatten().copied().collect()
        },
        |plan| plan.routes.len(),
        |plan, entity, element| plan.routes[entity].push(element),
        |plan, source_index| plan.elements[source_index],
        usize_element_source_key,
        0,
    )
}

#[test]
fn round_robin_keeps_a_pinned_route_unchanged() {
    let plan = Plan {
        elements: vec![9, 0, 1],
        routes: vec![vec![9], vec![]],
        pinned_element: Some(9),
        score: None,
    };
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Route", TypeId::of::<Vec<usize>>(), "routes").with_extractor(
            Box::new(EntityCollectionExtractor::new(
                "Route",
                "routes",
                |plan: &Plan| &plan.routes,
                |plan: &mut Plan| &mut plan.routes,
            )),
        ),
    );
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
    let mut scope = SolverScope::new(director);
    scope.start_solving();

    ASSIGNMENT_READS.set(0);
    phase().solve(&mut scope);
    assert_eq!(ASSIGNMENT_READS.get(), 1);

    assert_eq!(scope.working_solution().routes, vec![vec![9], vec![0, 1]]);
}

#[test]
fn public_round_robin_observes_ordinary_limits() {
    let plan = Plan {
        elements: vec![0, 1, 2],
        routes: vec![Vec::new()],
        pinned_element: None,
        score: None,
    };
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    scope.inphase_step_count_limit = Some(0);
    let mut phase = phase();

    phase.solve(&mut scope);

    assert_eq!(scope.working_solution().routes[0].len(), 0);
    assert_eq!(
        scope.terminal_reason(),
        SolverTerminalReason::TerminatedByConfig
    );
}

#[test]
fn public_round_robin_streams_progress_from_the_first_candidate() {
    let plan = Plan {
        elements: vec![0],
        routes: vec![Vec::new()],
        pinned_element: None,
        score: None,
    };
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
    let progress_events = Arc::new(AtomicUsize::new(0));
    let captured = Arc::clone(&progress_events);
    let mut scope = SolverScope::new_with_callback(
        director,
        move |progress: SolverProgressRef<'_, Plan>| {
            if progress.kind == SolverProgressKind::Progress {
                let phase = progress
                    .telemetry
                    .phases
                    .last()
                    .cloned()
                    .expect("construction progress should include phase telemetry");
                assert_eq!(phase.phase_type, "Round-Robin List Construction");
                assert!(phase.moves_generated > 0);
                assert!(phase.moves_evaluated > 0);
                captured.fetch_add(1, Ordering::SeqCst);
            }
        },
        None,
        None,
    );
    scope.start_solving();
    let mut phase = phase();

    phase.solve(&mut scope);

    assert!(progress_events.load(Ordering::SeqCst) > 0);
    assert!(scope.stats().moves_accepted() > 0);
    assert!(scope.stats().moves_applied() > 0);
}

#[test]
fn round_robin_final_progress_cancellation_overrides_exact_move_allowance() {
    use crate::builder::context::bind_runtime_list_source;
    use crate::scope::StepControlPolicy;
    use std::sync::atomic::AtomicBool;

    for cancel in [false, true] {
        let plan = Plan {
            elements: vec![7],
            routes: vec![vec![]],
            pinned_element: None,
            score: None,
        };
        let access = phase();
        let (mut source, unassigned) = bind_runtime_list_source(&access, &plan)
            .unwrap()
            .into_parts();
        let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
        let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
        let flag = AtomicBool::new(false);
        let mut scope = SolverScope::new_with_callback(
            director,
            |progress: SolverProgressRef<'_, Plan>| {
                if cancel && progress.kind == SolverProgressKind::Progress {
                    flag.store(true, Ordering::SeqCst);
                }
            },
            Some(&flag),
            None,
        );
        scope.start_solving();
        scope.inphase_move_count_limit = Some(1);
        let scores = scope.stats().score_calculations();
        run_round_robin(
            &access,
            &mut source,
            &unassigned,
            StepControlPolicy::ObserveConfigLimits,
            &mut scope,
        );
        let committed = u64::from(!cancel);
        assert_eq!(scope.stats().moves_evaluated(), 1);
        assert_eq!(scope.stats().moves_accepted(), committed);
        assert_eq!(scope.stats().moves_applied(), committed);
        assert_eq!(scope.stats().score_calculations(), scores + committed);
        if cancel {
            assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
            assert!(scope.working_solution().routes[0].is_empty());
            assert_eq!(*source.element(0), 7);
        } else {
            assert_eq!(scope.working_solution().routes, [vec![7]]);
        }
    }
}

#[test]
fn round_robin_moves_non_clone_payloads_only_for_committed_steps() {
    use crate::builder::context::bind_runtime_list_source;
    use crate::scope::StepControlPolicy;

    struct Payload(usize);
    let access = ListConstructionPhase::<Plan, Payload>::new(
        |plan| plan.elements.len(),
        |_| Vec::new(),
        |plan| plan.routes.len(),
        |plan, entity, value| plan.routes[entity].push(value.0),
        |plan, source| Payload(plan.elements[source]),
        |_, value| value.0,
        0,
    );
    let plan = Plan {
        elements: vec![7, 4, 9],
        routes: vec![vec![], vec![]],
        pinned_element: None,
        score: None,
    };
    let (mut source, unassigned) = bind_runtime_list_source(&access, &plan)
        .unwrap()
        .into_parts();
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    scope.inphase_step_count_limit = Some(2);
    run_round_robin(
        &access,
        &mut source,
        &unassigned,
        StepControlPolicy::ObserveConfigLimits,
        &mut scope,
    );
    assert_eq!(scope.working_solution().routes, [vec![7], vec![4]]);
    assert_eq!(source.element(2).0, 9);
}
