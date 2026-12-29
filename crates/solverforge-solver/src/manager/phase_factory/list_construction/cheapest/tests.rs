use std::any::TypeId;
use std::sync::{Arc, Mutex};

use solverforge_core::domain::{
    EntityCollectionExtractor, EntityDescriptor, PlanningSolution, SolutionDescriptor,
};
use solverforge_core::score::{HardSoftScore, SoftScore};
use solverforge_scoring::{ConstraintMetadata, Director, ScoreDirector};

use super::*;
use crate::builder::context::list::usize_element_source_key;
use crate::builder::context::{bind_runtime_list_source, ListConstructionKernelError};
use crate::manager::SolverTerminalReason;
use crate::phase::Phase;
use crate::scope::{SolverProgressKind, SolverProgressRef, SolverScope};

#[path = "tests/parity.rs"]
mod parity;

#[derive(Clone, Debug)]
struct Plan {
    elements: Vec<usize>,
    routes: Vec<Vec<usize>>,
    /// A route holding this element is pinned.
    pinned_element: Option<usize>,
    score: Option<HardSoftScore>,
}

impl PlanningSolution for Plan {
    type Score = HardSoftScore;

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

fn descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("CheapestPlan", TypeId::of::<Plan>())
}

fn element_count(plan: &Plan) -> usize {
    plan.elements.len()
}

fn assigned(plan: &Plan) -> Vec<usize> {
    plan.routes.iter().flatten().copied().collect()
}

fn entity_count(plan: &Plan) -> usize {
    plan.routes.len()
}

fn list_len(plan: &Plan, entity: usize) -> usize {
    plan.routes[entity].len()
}

fn list_insert(plan: &mut Plan, entity: usize, position: usize, element: usize) {
    plan.routes[entity].insert(position, element);
}

fn list_remove(plan: &mut Plan, entity: usize, position: usize) -> usize {
    plan.routes[entity].remove(position)
}

fn index_to_element(plan: &Plan, source_index: usize) -> usize {
    plan.elements[source_index]
}

fn phase() -> ListCheapestInsertionPhase<Plan, usize> {
    ListCheapestInsertionPhase::new(
        element_count,
        assigned,
        entity_count,
        list_len,
        list_insert,
        list_remove,
        index_to_element,
        usize_element_source_key,
        0,
    )
}

struct TestDirector {
    working_solution: Plan,
    descriptor: SolutionDescriptor,
    score_fn: fn(&Plan) -> HardSoftScore,
}

impl TestDirector {
    fn new(working_solution: Plan, score_fn: fn(&Plan) -> HardSoftScore) -> Self {
        Self {
            working_solution,
            descriptor: descriptor(),
            score_fn,
        }
    }
}

impl Director<Plan> for TestDirector {
    fn working_solution(&self) -> &Plan {
        &self.working_solution
    }

    fn working_solution_mut(&mut self) -> &mut Plan {
        &mut self.working_solution
    }

    fn calculate_score(&mut self) -> HardSoftScore {
        let score = (self.score_fn)(&self.working_solution);
        self.working_solution.set_score(Some(score));
        score
    }

    fn solution_descriptor(&self) -> &SolutionDescriptor {
        &self.descriptor
    }

    fn clone_working_solution(&self) -> Plan {
        self.working_solution.clone()
    }

    fn before_variable_changed(&mut self, _: usize, _: usize) {}

    fn after_variable_changed(&mut self, _: usize, _: usize) {}

    fn entity_count(&self, descriptor_index: usize) -> Option<usize> {
        (descriptor_index == 0).then_some(self.working_solution.routes.len())
    }

    fn total_entity_count(&self) -> Option<usize> {
        Some(self.working_solution.routes.len())
    }

    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>> {
        Vec::new()
    }
}

fn director(plan: Plan, score: fn(&Plan) -> HardSoftScore) -> TestDirector {
    TestDirector::new(plan, score)
}

#[test]
fn cheapest_insertion_excludes_pinned_owners_from_score_trials() {
    let plan = Plan {
        elements: vec![9, 0],
        routes: vec![vec![9], vec![]],
        pinned_element: Some(9),
        score: None,
    };
    let mut director = director(plan, zero_score);
    director.descriptor = descriptor().with_entity(
        EntityDescriptor::new("Route", TypeId::of::<Vec<usize>>(), "routes").with_extractor(
            Box::new(EntityCollectionExtractor::new(
                "Route",
                "routes",
                |plan: &Plan| &plan.routes,
                |plan: &mut Plan| &mut plan.routes,
            )),
        ),
    );
    let mut scope = SolverScope::new(director);
    scope.start_solving();

    phase().solve(&mut scope);

    assert_eq!(scope.working_solution().routes, vec![vec![9], vec![0]]);
}

fn zero_score(_: &Plan) -> HardSoftScore {
    HardSoftScore::ZERO
}

fn assigned_count_score(plan: &Plan) -> HardSoftScore {
    HardSoftScore::of_soft(plan.routes.iter().map(Vec::len).sum::<usize>() as i64)
}

fn unit_duration(_: &Plan, _: usize) -> usize {
    1
}

fn zero_precedes_one(_: &Plan, element: usize, out: &mut Vec<usize>) {
    if element == 0 {
        out.push(1);
    }
}

#[test]
fn duplicate_declared_source_key_fails_before_cheapest_construction() {
    let plan = Plan {
        elements: vec![7, 7],
        routes: vec![Vec::new()],
        pinned_element: None,
        score: None,
    };
    assert!(matches!(
        bind_runtime_list_source(&phase(), &plan),
        Err(ListConstructionKernelError::DuplicateDeclaredElement {
            first_source_index: 0,
            duplicate_source_index: 1,
        })
    ));
}

#[test]
fn public_cheapest_observes_ordinary_limits() {
    let plan = Plan {
        elements: vec![0, 1, 2],
        routes: vec![Vec::new()],
        pinned_element: None,
        score: None,
    };
    let mut scope = SolverScope::new(director(plan, zero_score));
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
fn public_cheapest_streams_progress_from_the_first_candidate() {
    let plan = Plan {
        elements: vec![0],
        routes: vec![Vec::new()],
        pinned_element: None,
        score: None,
    };
    let progress_events = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&progress_events);
    let mut scope = SolverScope::new_with_callback(
        director(plan, assigned_count_score),
        move |progress: SolverProgressRef<'_, Plan>| {
            if progress.kind == SolverProgressKind::Progress {
                let phase = progress
                    .telemetry
                    .phases
                    .last()
                    .cloned()
                    .expect("construction progress should include phase telemetry");
                captured
                    .lock()
                    .expect("progress recorder should lock")
                    .push((phase, progress.current_score.copied()));
            }
        },
        None,
        None,
    );
    scope.start_solving();
    assert_eq!(scope.calculate_score(), HardSoftScore::ZERO);
    let mut phase = phase();

    phase.solve(&mut scope);

    let events = progress_events
        .lock()
        .expect("progress recorder should lock");
    let (first, current_score) = events
        .first()
        .expect("the first evaluated construction candidate should publish progress");
    assert_eq!(first.phase_type, "Cheapest-Insertion Construction");
    assert!(first.moves_generated > 0);
    assert!(first.moves_evaluated > 0);
    assert_eq!(*current_score, Some(HardSoftScore::ZERO));
    assert!(scope.stats().moves_accepted() > 0);
    assert!(scope.stats().moves_applied() > 0);
}

#[test]
fn precedence_downstream_breaks_cheapest_ties_without_reconstructing_payload_identity() {
    let plan = Plan {
        elements: vec![1, 0],
        routes: vec![Vec::new()],
        pinned_element: None,
        score: None,
    };
    let mut scope = SolverScope::new(director(plan, zero_score));
    scope.start_solving();
    let mut phase = phase().with_precedence_hooks(Some(unit_duration), Some(zero_precedes_one));

    phase.solve(&mut scope);

    assert_eq!(scope.working_solution().routes, vec![vec![1, 0]]);
}

#[derive(Clone, Copy)]
struct Opaque(usize);

#[derive(Clone)]
struct OpaquePlan {
    elements: Vec<Opaque>,
    routes: Vec<Vec<Opaque>>,
    score: Option<SoftScore>,
}

impl PlanningSolution for OpaquePlan {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn opaque_phase() -> ListCheapestInsertionPhase<OpaquePlan, Opaque> {
    ListCheapestInsertionPhase::new(
        |plan| plan.elements.len(),
        |plan| plan.routes.iter().flatten().copied().collect(),
        |plan| plan.routes.len(),
        |plan, entity| plan.routes[entity].len(),
        |plan, entity, position, value| plan.routes[entity].insert(position, value),
        |plan, entity, position| plan.routes[entity].remove(position),
        |plan, source_index| plan.elements[source_index],
        |_, value| value.0,
        0,
    )
}

#[test]
fn cheapest_requires_only_the_explicit_source_key_not_payload_equality_or_hashing() {
    let plan = OpaquePlan {
        elements: vec![Opaque(1), Opaque(2), Opaque(3)],
        routes: vec![Vec::new()],
        score: None,
    };
    let descriptor = SolutionDescriptor::new("OpaquePlan", TypeId::of::<OpaquePlan>());
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
    let mut scope = SolverScope::new(director);
    let mut phase = opaque_phase();

    phase.solve(&mut scope);

    assert_eq!(
        scope.working_solution().routes[0]
            .iter()
            .map(|value| value.0)
            .collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
}

#[test]
fn ordering_borrows_non_clone_payloads_and_breaks_ties_by_source() {
    use super::super::order::ordered_elements;
    use crate::builder::context::SourceElement;

    struct Payload(i64);
    let entries = [3, 1, 3].map(Payload);
    let views = [2, 0, 1].into_iter().map(|source_index| SourceElement {
        source_index,
        element: &entries[source_index],
    });
    let mut reads = 0;
    let ordered = ordered_elements(
        views,
        |payload| {
            reads += 1;
            payload.0
        },
        || false,
    )
    .unwrap();
    assert_eq!(reads, entries.len());
    assert_eq!(ordered.len(), entries.len());
    for (entry, original) in ordered.into_iter().zip([1, 0, 2]) {
        assert!(std::ptr::eq(entry.element, &entries[original]));
    }
}

#[test]
fn cheapest_stops_during_precedence_setup_before_scoring() {
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    use std::sync::atomic::{AtomicBool, Ordering};
    static CANCEL: AtomicBool = AtomicBool::new(false);
    thread_local! {
        static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let plan = Plan {
        elements: (0..GENERATION_POLL_INTERVAL * 3).collect(),
        routes: vec![vec![]],
        pinned_element: None,
        score: None,
    };
    CANCEL.store(false, Ordering::SeqCst);
    READS.set(0);
    let mut scope = SolverScope::new(director(plan, zero_score)).with_terminate(Some(&CANCEL));
    scope.start_solving();
    phase()
        .with_precedence_hooks(
            Some(unit_duration),
            Some(|_, _, _| {
                READS.set(READS.get() + 1);
                CANCEL.store(true, Ordering::SeqCst);
            }),
        )
        .solve(&mut scope);
    assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
    assert_eq!(scope.stats().moves_evaluated(), 0);
    assert!(scope.working_solution().routes[0].is_empty());
    assert!(
        (1..=GENERATION_POLL_INTERVAL).contains(&READS.get()),
        "{} callbacks",
        READS.get()
    );
}
