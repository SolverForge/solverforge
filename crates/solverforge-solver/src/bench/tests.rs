//! The `__bench` handles enumerate exactly the stream the standalone
//! list-change oracle enumerates, through the compiled runtime's cursor.

use std::any::TypeId;

use solverforge_config::{
    ListChangeMoveConfig, LocalSearchConfig, MoveSelectorConfig, PhaseConfig, SelectionOrder,
    SolverConfig,
};
use solverforge_core::domain::{
    EntityCollectionExtractor, EntityDescriptor, PlanningSolution, SolutionDescriptor,
    VariableDescriptor,
};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;

use super::{CandidateVisitor, CompiledRuntimeRunner};
use crate::builder::{ListVariableSlot, RuntimeModel, SearchContext, VariableSlot};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::entity::FromSolutionEntitySelector;
use crate::heuristic::selector::list_change::ListChangeMoveSelector;
use crate::heuristic::selector::move_selector::{
    MoveCandidateRef, MoveSelector, MoveStreamContext,
};
use crate::heuristic::selector::DefaultCrossEntityDistanceMeter;
use crate::stats::CandidateTraceIdentity;

type Meter = DefaultCrossEntityDistanceMeter;

#[derive(Clone, Debug)]
struct Routes {
    routes: Vec<Vec<usize>>,
    pinned: Option<usize>,
    stops: usize,
    score: Option<SoftScore>,
}

impl PlanningSolution for Routes {
    type Score = SoftScore;
    const HAS_PINNED_ENTITIES: bool = true;

    fn is_entity_pinned(&self, _: usize, owner: usize) -> bool {
        self.pinned == Some(owner)
    }

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Routes", TypeId::of::<Routes>()).with_entity(
        EntityDescriptor::new("Route", TypeId::of::<Vec<usize>>(), "routes")
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Route",
                "routes",
                |plan: &Routes| &plan.routes,
                |plan: &mut Routes| &mut plan.routes,
            )))
            .with_variable(VariableDescriptor::list("visits")),
    )
}

fn director() -> ScoreDirector<Routes, ()> {
    let plan = Routes {
        routes: vec![vec![0, 1, 2], vec![3, 4], vec![5, 6, 7]],
        score: None,
        stops: 8,
        pinned: None,
    };
    ScoreDirector::simple(plan, descriptor(), |plan, _| plan.routes.len())
}

fn route_count(plan: &Routes) -> usize {
    plan.routes.len()
}

fn element_count(plan: &Routes) -> usize {
    plan.stops
}

fn assigned(plan: &Routes) -> Vec<usize> {
    plan.routes.iter().flatten().copied().collect()
}

fn len(plan: &Routes, route: usize) -> usize {
    plan.routes[route].len()
}

fn get(plan: &Routes, route: usize, position: usize) -> Option<usize> {
    plan.routes.get(route)?.get(position).copied()
}

fn set(plan: &mut Routes, route: usize, position: usize, value: usize) {
    plan.routes[route][position] = value;
}

fn remove(plan: &mut Routes, route: usize, position: usize) -> Option<usize> {
    (position < plan.routes[route].len()).then(|| plan.routes[route].remove(position))
}

fn take(plan: &mut Routes, route: usize, position: usize) -> usize {
    plan.routes[route].remove(position)
}

fn insert(plan: &mut Routes, route: usize, position: usize, value: usize) {
    plan.routes[route].insert(position, value);
}

fn reverse(plan: &mut Routes, route: usize, start: usize, end: usize) {
    plan.routes[route][start..end].reverse();
}

fn drain(plan: &mut Routes, route: usize, start: usize, end: usize) -> Vec<usize> {
    plan.routes[route].drain(start..end).collect()
}

fn splice(plan: &mut Routes, route: usize, position: usize, values: Vec<usize>) {
    plan.routes[route].splice(position..position, values);
}

fn element(_: &Routes, index: usize) -> usize {
    index
}

fn key(_: &Routes, element: &usize) -> usize {
    *element
}

fn route_slot() -> ListVariableSlot<Routes, usize, Meter, Meter> {
    ListVariableSlot::new(
        "Route",
        element_count,
        assigned,
        len,
        remove,
        insert,
        get,
        set,
        reverse,
        drain,
        splice,
        take,
        insert,
        element,
        key,
        route_count,
        Meter::default(),
        Meter::default(),
        "visits",
        0,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
}

fn context() -> SearchContext<Routes, usize, Meter, Meter> {
    let slot = route_slot();
    SearchContext::new(
        descriptor(),
        RuntimeModel::new(vec![VariableSlot::List(slot)]),
        Some(7),
    )
    .expect("the test model binds to its descriptor")
}

#[test]
fn first_fit_counts_rejected_fixed_owners_against_the_move_limit() {
    use crate::{Phase, SolverScope};
    use solverforge_config::{ConstructionHeuristicConfig, ConstructionHeuristicType};

    for limit in 1..=4 {
        let mut config = SolverConfig {
            random_seed: Some(7),
            phases: vec![PhaseConfig::ConstructionHeuristic(
                ConstructionHeuristicConfig {
                    construction_heuristic_type: ConstructionHeuristicType::FirstFit,
                    ..ConstructionHeuristicConfig::default()
                },
            )],
            ..SolverConfig::default()
        };
        // Only the fourth stop can be inserted: the first three require a pinned route.
        let slot =
            route_slot().with_element_owner_fn(Some(|_, stop| Some(usize::from(*stop == 3))));
        let model = RuntimeModel::new(vec![VariableSlot::List(slot)]);
        let context = SearchContext::new(descriptor(), model, Some(7)).unwrap();
        let mut runner = CompiledRuntimeRunner::compile(&mut config, context).unwrap();
        let plan = Routes {
            routes: vec![vec![], vec![]],
            pinned: Some(0),
            stops: 4,
            score: None,
        };
        let mut scope = SolverScope::new(ScoreDirector::simple(plan, descriptor(), |p, _| {
            p.routes.len()
        }));
        scope.start_solving();
        scope.inphase_move_count_limit = Some(limit);
        runner.solve(&mut scope);
        assert_eq!(scope.stats().moves_evaluated(), limit);
        assert_eq!(scope.stats().moves_applied(), u64::from(limit == 4));
        assert!(scope.working_solution().routes[0].is_empty());
        assert_eq!(scope.working_solution().routes[1].contains(&3), limit == 4);
    }
}

fn list_change_config() -> SolverConfig {
    SolverConfig {
        random_seed: Some(7),
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            move_selector: Some(MoveSelectorConfig::ListChangeMoveSelector(
                ListChangeMoveConfig {
                    selection_order: Some(SelectionOrder::Original),
                    ..ListChangeMoveConfig::default()
                },
            )),
            ..LocalSearchConfig::default()
        })],
        ..SolverConfig::default()
    }
}

struct Identity;

impl CandidateVisitor<Routes> for Identity {
    type Output = CandidateTraceIdentity;

    fn visit<M: Move<Routes>>(self, candidate: MoveCandidateRef<'_, Routes, M>) -> Self::Output {
        candidate
            .candidate_trace_identity()
            .expect("list-change candidates expose a logical identity")
    }
}

#[test]
fn compiled_list_change_cursor_matches_the_standalone_oracle() {
    let mut director = director();
    let mut neighborhood = CompiledRuntimeRunner::compile(&mut list_change_config(), context())
        .expect("the configuration compiles")
        .into_local_search_neighborhood()
        .expect("the first phase is an acceptor/forager local search");
    let mut compiled = Vec::new();
    let mut cursor = neighborhood.open_cursor(&director, MoveStreamContext::new(0, 7, None));
    while let Some(id) = cursor.next_candidate(&mut director) {
        compiled.push(
            cursor
                .visit_candidate(id, Identity)
                .expect("live candidate"),
        );
        assert!(cursor.release_candidate(id));
    }
    drop(cursor);

    let oracle = ListChangeMoveSelector::<Routes, usize, _>::new(
        FromSolutionEntitySelector::new(0),
        len,
        get,
        remove,
        insert,
        "visits",
        0,
    );
    let expected = oracle
        .iter_moves(&director)
        .map(|mov| {
            mov.candidate_trace_identity()
                .expect("list-change moves expose a logical identity")
        })
        .collect::<Vec<_>>();

    assert!(!expected.is_empty());
    assert_eq!(compiled, expected);
}

#[test]
fn handoffs_reject_a_phase_of_the_other_kind() {
    let runner = CompiledRuntimeRunner::compile(&mut list_change_config(), context())
        .expect("the configuration compiles");
    assert!(runner.into_scalar_construction_placer().is_none());
}
