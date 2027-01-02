//! A spilled repair from the first window must outlive two full later windows.

use std::any::TypeId;
use std::borrow::Cow;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};

use rand::{rngs::StdRng, RngExt, SeedableRng};
use solverforge_core::domain::{
    EntityDescriptor, PlanningSolution, SolutionDescriptor, VariableDescriptor,
};
use solverforge_core::score::SoftScore;
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::api::constraint_set::IncrementalConstraint;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{Director, IncrementalUniConstraint, ScoreDirector};

use super::super::EvaluatorPool;
use crate::heuristic::r#move::list_kernel::{
    ruin_do_move, ruin_is_doable, ruin_left_solution_unchanged, ruin_tabu_signature, ruin_trial,
    ruin_undo_move, RecreateDestinations, RepairBudget, RuinSources, RuinUndo,
    StaticListRuinAccess,
};
use crate::heuristic::r#move::{Move, MoveTabuSignature};
use crate::heuristic::selector::move_selector::{
    ArenaMoveCursor, CandidateId, MoveCandidateRef, MoveCursor, MoveStreamContext,
    ResourceMoveCursor,
};
use crate::phase::localsearch::phase::{solve_local_search_with_evaluator, REPAIR_PICKED};
use crate::phase::localsearch::{AcceptedCountForager, HillClimbingAcceptor, MoveCursorSource};
use crate::realtime::problem_change::ClosureProblemChange;
use crate::scope::SolverScope;

#[derive(Clone, Debug)]
struct Stop {
    id: usize,
    location: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
struct Plan {
    routes: Vec<Vec<usize>>,
    stops: Vec<Stop>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
    fn update_entity_shadows(&mut self, descriptor: usize, owner: usize) {
        if descriptor == 0 {
            for (index, &id) in self.routes[owner].iter().enumerate() {
                self.stops[id].location = Some((owner, index));
            }
        }
    }
    fn update_all_shadows(&mut self) {
        for stop in &mut self.stops {
            stop.location = None;
        }
        for owner in 0..self.routes.len() {
            self.update_entity_shadows(0, owner);
        }
    }
    fn list_shadow_elements(&self, descriptor: usize, owner: usize) -> Option<(usize, &[usize])> {
        (descriptor == 0).then(|| (1, self.routes[owner].as_slice()))
    }
    fn clear_list_shadows(&mut self, element: usize) {
        self.stops[element].location = None;
    }
}

// Every transfer improves the score. Decreasing weights make ascending order
// the unique cheapest insertion order on the destination route.
fn constraints(_: &Plan) -> (impl IncrementalConstraint<Plan, SoftScore>,) {
    (IncrementalUniConstraint::new(
        ConstraintRef::new("", "stop cost"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.stops.as_slice()) as fn(&Plan) -> &[Stop],
            ChangeSource::Descriptor(1),
        ),
        |_: &Plan, _: &Stop| true,
        |stop: &Stop| {
            SoftScore::of(match stop.location {
                Some((0, _)) => 1000,
                Some((1, index)) => ((11 - stop.id) * index) as i64,
                _ => 2000,
            })
        },
        false,
    ),)
}

// REPAIR_PICKED runs on the coordinator; the owner hook also runs on Rayon.
static COMMIT: AtomicBool = AtomicBool::new(false);
static PICK_GENERATION: AtomicU64 = AtomicU64::new(u64::MAX);
static SEARCHES: AtomicUsize = AtomicUsize::new(0);
static WINNER_STORAGE: AtomicUsize = AtomicUsize::new(0);
static ROLLBACKS: AtomicUsize = AtomicUsize::new(0);

const ACCESS: StaticListRuinAccess<Plan, usize> = StaticListRuinAccess {
    entity_count: |p| p.routes.len(),
    list_len: |p, owner| p.routes[owner].len(),
    list_get: |p, owner, index| p.routes[owner].get(index).copied(),
    list_remove: |p, owner, index| p.routes[owner].remove(index),
    list_insert: |p, owner, index, stop| p.routes[owner].insert(index, stop),
    element_owner_fn: Some(|_, _| {
        assert!(!COMMIT.load(SeqCst), "placement search during commit");
        SEARCHES.fetch_add(1, SeqCst);
        None
    }),
    precedence_element_count: None,
    precedence_index_to_element: None,
    precedence_successors_fn: None,
    variable_name: "visits",
    descriptor_index: 0,
    list_field: None,
};

#[derive(Debug)]
struct Repair(RuinSources);

impl Move<Plan> for Repair {
    type Undo = RuinUndo;
    fn is_doable<D: Director<Plan>>(&self, d: &D) -> bool {
        ruin_is_doable(&ACCESS, &self.0, d, &mut ())
    }
    fn do_move<D: Director<Plan>>(&self, d: &mut D) -> RuinUndo {
        ruin_do_move(&ACCESS, &self.0, false, &RecreateDestinations::ALL, d)
    }
    fn undo_move<D: Director<Plan>>(&self, d: &mut D, undo: RuinUndo) {
        ruin_undo_move(&ACCESS, &self.0, &undo, d);
    }
    fn left_solution_unchanged(&self, undo: &RuinUndo) -> bool {
        ruin_left_solution_unchanged(&self.0, undo)
    }
    fn descriptor_index(&self) -> usize {
        0
    }
    fn entity_indices(&self) -> &[usize] {
        &[0, 1]
    }
    fn variable_name(&self) -> &str {
        "visits"
    }
    fn tabu_signature<D: Director<Plan>>(&self, d: &D) -> Cow<'_, MoveTabuSignature> {
        Cow::Owned(ruin_tabu_signature(
            &ACCESS,
            &self.0,
            self.entity_indices(),
            d,
        ))
    }
}

#[derive(Debug)]
struct Source;
struct Cursor(ArenaMoveCursor<Plan, Repair>);

impl MoveCursorSource<Plan, Repair> for Source {
    type Resources = ();
    type Cursor<'a> = Cursor;
    fn open_cursor<D: Director<Plan>>(
        &mut self,
        _: &mut (),
        director: &D,
        _: MoveStreamContext,
    ) -> Cursor {
        let plan = director.working_solution();
        let pair = if PICK_GENERATION.load(SeqCst) == u64::MAX {
            [2, 1]
        } else {
            [1, 2]
        };
        assert_eq!(plan.routes[0][1..3], pair);
        assert_eq!(plan.stops[pair[0]].location, Some((0, 1)));
        assert_eq!(plan.stops[pair[1]].location, Some((0, 2)));
        // Exhaust the stale step after one window. Its consumption sets the
        // fresh window width to three, so the winner survives two later windows.
        let draws = if pair == [2, 1] { 3 } else { 9 };
        Cursor(ArenaMoveCursor::from_moves((1..=9).rev().take(draws).map(
            |count| Repair(RuinSources::single(0, (1..=count).collect())),
        )))
    }
}

impl ResourceMoveCursor<Plan, Repair, ()> for Cursor {
    type View<'v>
        = MoveCandidateRef<'v, Plan, Repair>
    where
        Self: 'v,
        Repair: 'v;

    fn is_repair(_: &Repair) -> bool {
        true
    }
    fn trial<D: Director<Plan>, F: Fn() -> bool>(
        m: &Repair,
        d: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> RuinUndo {
        let before = SEARCHES.load(SeqCst);
        let undo = ruin_trial(&ACCESS, &m.0, false, &RecreateDestinations::ALL, d, budget);
        assert!(SEARCHES.load(SeqCst) > before);
        assert_eq!(undo.len(), m.0.position_count());
        if undo.len() == 9 {
            assert!(undo.spilled());
            WINNER_STORAGE.store(undo.as_ptr() as usize, SeqCst);
        }
        undo
    }
    fn undo_trial<D: Director<Plan>>(
        m: &Repair,
        d: &mut D,
        undo: RuinUndo,
        retained: &mut Option<RuinUndo>,
    ) {
        ruin_undo_move(&ACCESS, &m.0, &undo, d);
        *retained = Some(undo);
        ROLLBACKS.fetch_add(1, SeqCst);
    }
    fn replay<D: Director<Plan>>(m: &Repair, steps: &RuinUndo, d: &mut D) {
        assert!(COMMIT.load(SeqCst));
        assert_eq!(steps.as_ptr() as usize, WINNER_STORAGE.load(SeqCst));
        assert_eq!(m.0.position_count(), 9);
        m.0.replay(&ACCESS, steps, d);
    }
    fn next_candidate_with_resources<D: Director<Plan>>(
        &mut self,
        d: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        let id = self.0.next_candidate(d.working_solution())?;
        // Each new window must follow a complete rollback of the previous one.
        assert_eq!(ROLLBACKS.load(SeqCst), id.index() / 3 * 3);
        Some(id)
    }
    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, Plan, Repair>> {
        self.0.candidate(id)
    }
    fn take_candidate(&mut self, id: CandidateId) -> Repair {
        self.0.take_candidate(id)
    }
    fn apply_owned_candidate<D: Director<Plan>>(&mut self, id: CandidateId, d: &mut D) {
        self.0.apply_owned_candidate(id, d);
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.0.release_candidate(id)
    }
    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

fn assert_winner(plan: &Plan) {
    assert_eq!(plan.routes[0], [0]);
    assert_eq!(plan.routes[1], [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    let mut penalty = 0;
    for (owner, route) in plan.routes.iter().enumerate() {
        for (index, &id) in route.iter().enumerate() {
            assert_eq!(plan.stops[id].location, Some((owner, index)));
            penalty += if owner == 0 { 1000 } else { (11 - id) * index };
        }
    }
    assert_eq!(plan.score, Some(SoftScore::of(-(penalty as i64))));
}

#[test]
fn earlier_window_repair_replays_on_every_replica_without_placement_search() {
    let mut plan = Plan {
        routes: vec![(0..10).collect(), vec![10]],
        stops: (0..11).map(|id| Stop { id, location: None }).collect(),
        score: None,
    };
    plan.routes[0].swap(1, 2);
    plan.update_all_shadows();
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>())
        .with_entity(
            EntityDescriptor::new("Route", TypeId::of::<Vec<usize>>(), "routes")
                .with_variable(VariableDescriptor::list("visits")),
        )
        .with_entity(EntityDescriptor::new("Stop", TypeId::of::<Stop>(), "stops"));
    let set = constraints(&plan);
    let director = ScoreDirector::with_replicas(plan, set, constraints, &descriptor, |p, i| {
        if i == 0 {
            p.routes.len()
        } else {
            p.stops.len()
        }
    });
    let mut scope = SolverScope::new(director).with_seed(19);
    scope.start_solving();
    let generation = scope.working_solution_generation();
    // Keep every source coordinate valid but change which stops it names.
    let change = ClosureProblemChange::<Plan, _>::new("exchange stops", |d| {
        let plan = d.working_solution_mut();
        plan.routes[0].swap(1, 2);
        plan.update_all_shadows();
    });
    let mut evaluator = (EvaluatorPool::new(3), Some(change));
    REPAIR_PICKED.set(Some(|generation| {
        assert_eq!(ROLLBACKS.swap(0, SeqCst), 3);
        PICK_GENERATION.store(generation, SeqCst);
        // Replay remains forbidden until a fresh trial wins on the new generation.
        REPAIR_PICKED.set(Some(|current| {
            assert_eq!(current, PICK_GENERATION.load(SeqCst));
            assert_eq!(ROLLBACKS.load(SeqCst), 9);
            COMMIT.store(true, SeqCst);
        }));
    }));
    solve_local_search_with_evaluator(
        &mut Source,
        &mut (),
        &mut HillClimbingAcceptor::new(),
        &mut AcceptedCountForager::new(9, false),
        Some(1),
        &mut evaluator,
        &mut scope,
    );
    let (mut pool, pending) = evaluator;
    assert!(pending.is_none());
    assert_eq!(scope.stats().problem_changes_applied(), 1);
    assert_eq!(PICK_GENERATION.load(SeqCst), generation + 1);
    assert_eq!(scope.working_solution_generation(), generation + 2);
    // Only the two step openings draw seeds; replay consumes no solver RNG.
    let mut expected = StdRng::seed_from_u64(19);
    let _ = expected.random::<u64>();
    let _ = expected.random::<u64>();
    assert_eq!(scope.random_u64(), expected.random::<u64>());
    assert_eq!(scope.stats().moves_evaluated(), 12);
    assert_eq!(scope.stats().moves_applied(), 1);
    assert_winner(scope.working_solution());
    assert_eq!(pool.replicas().count(), 2);
    for replica in pool.replicas() {
        assert_winner(replica.working_solution());
    }
    assert!(
        !pool.sync(&scope),
        "commit must mark the replicas synchronized"
    );
}

fn trial_until<D: Director<Plan>>(
    access: &StaticListRuinAccess<Plan, usize>,
    sources: &RuinSources,
    d: &mut D,
    cancel_at: usize,
) -> (RuinUndo, bool, usize) {
    let polls = Cell::new(0);
    let stop = || {
        polls.set(polls.get() + 1);
        polls.get() == cancel_at
    };
    let mut budget = RepairBudget::new(&stop, None);
    let undo = ruin_trial(
        access,
        sources,
        false,
        &RecreateDestinations::ALL,
        d,
        &mut budget,
    );
    (undo, budget.interrupted, polls.get())
}

#[test]
fn cancellation_at_each_repair_poll_restores_shadows_and_incremental_score() {
    // The owner hook of ACCESS feeds the replay test's process-wide counters.
    let access = StaticListRuinAccess {
        element_owner_fn: None,
        ..ACCESS
    };
    let sources = RuinSources::single(0, (1..=3).collect());
    let mut root = Plan {
        routes: vec![(0..4).collect(), vec![4]],
        stops: (0..5).map(|id| Stop { id, location: None }).collect(),
        score: None,
    };
    root.update_all_shadows();
    let set = constraints(&root);
    let mut d = ScoreDirector::new(root.clone(), set);
    let baseline = d.calculate_score();
    let mark = d.snapshot_score_state();

    let (steps, interrupted, polls) = trial_until(&access, &sources, &mut d, 0);
    assert!(!interrupted);
    let repaired = d.working_solution().routes.clone();
    assert_eq!(repaired[0], [0]);
    let score = d.calculate_score();
    assert!(score > baseline);
    assert_eq!(d.fresh_score(), Some(score));
    ruin_undo_move(&access, &sources, &steps, &mut d);

    for cancel_at in 1..=polls {
        let (partial, interrupted, _) = trial_until(&access, &sources, &mut d, cancel_at);
        assert!(interrupted && partial.is_empty(), "poll {cancel_at}");
        // The repair itself must restore the root, before any outer rollback.
        let plan = d.working_solution();
        assert_eq!(plan.routes, root.routes, "poll {cancel_at}");
        assert!(
            plan.stops
                .iter()
                .map(|stop| stop.location)
                .eq(root.stops.iter().map(|stop| stop.location)),
            "poll {cancel_at}"
        );
        assert_eq!(d.calculate_score(), baseline, "poll {cancel_at}");
        assert_eq!(d.snapshot_score_state(), mark, "poll {cancel_at}");

        let (retry, interrupted, _) = trial_until(&access, &sources, &mut d, 0);
        assert!(!interrupted);
        assert_eq!(retry, steps, "poll {cancel_at}");
        assert_eq!(d.working_solution().routes, repaired);
        assert_eq!(d.calculate_score(), score, "poll {cancel_at}");
        ruin_undo_move(&access, &sources, &retry, &mut d);
    }
}
