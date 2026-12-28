use super::*;
use solverforge_scoring::{EditCoupling, ListField};

/// Route-local cost: each route pays its stop-to-stop gaps, a load term and
/// an owner-specific weight on its first stop, so owners are asymmetric and
/// many insertions tie.
fn route_local_cost(solution: &VrpSolution) -> SoftScore {
    let mut cost = 0i64;
    for (owner, route) in solution.routes.iter().enumerate() {
        let gaps: i64 = route
            .stops
            .windows(2)
            .map(|pair| i64::from((pair[0] - pair[1]).abs() / 3))
            .sum();
        let load = (route.stops.len() as i64).pow(2);
        let first = route
            .stops
            .first()
            .map_or(0, |&stop| i64::from(stop % 4) * owner as i64);
        cost += gaps + load + first;
    }
    SoftScore::of(-cost)
}

/// `route_local_cost`, declaring the coupling it has: a sum of per-route
/// terms, so edits to different routes score independently.
struct RouteLocalCost {
    inner: RouteScoreConstraint,
}

impl SingleConstraint for RouteLocalCost {}

impl IncrementalConstraint<VrpSolution, SoftScore> for RouteLocalCost {
    fn evaluate(&self, solution: &VrpSolution) -> SoftScore {
        self.inner.evaluate(solution)
    }

    fn match_count(&self, solution: &VrpSolution) -> usize {
        self.inner.match_count(solution)
    }

    fn initialize(&mut self, solution: &VrpSolution) -> SoftScore {
        self.inner.initialize(solution)
    }

    fn on_insert(&mut self, solution: &VrpSolution, entity: usize, descriptor: usize) -> SoftScore {
        self.inner.on_insert(solution, entity, descriptor)
    }

    fn on_retract(&mut self, _: &VrpSolution, _: usize, _: usize) -> SoftScore {
        // Retract the old total separately so moving between opposite score
        // extremes never requires a single unrepresentable constraint delta.
        -std::mem::take(&mut self.inner.current_score)
    }

    fn reset(&mut self) {
        self.inner.reset();
    }

    fn constraint_ref(&self) -> &ConstraintRef {
        self.inner.constraint_ref()
    }

    fn edit_coupling(&self, _: &VrpSolution, _: usize, _: ListField<VrpSolution>) -> EditCoupling {
        EditCoupling::Independent
    }
}

/// The stops are `i32` values, not element indexes; the declared coupling
/// never reads the lists.
fn no_index_list(_: &VrpSolution, _: usize) -> &[usize] {
    &[]
}

fn director_for(routes: &[Vec<i32>]) -> ScoreDirector<VrpSolution, RouteLocalCost> {
    director_with_cost(routes, route_local_cost)
}

fn director_with_cost(
    routes: &[Vec<i32>],
    cost: fn(&VrpSolution) -> SoftScore,
) -> ScoreDirector<VrpSolution, RouteLocalCost> {
    let solution = VrpSolution {
        routes: routes
            .iter()
            .map(|stops| Route {
                stops: stops.clone(),
                pinned: false,
            })
            .collect(),
        score: None,
    };
    let mut director = ScoreDirector::with_descriptor(
        solution,
        RouteLocalCost {
            inner: RouteScoreConstraint::new(cost),
        },
        solution_descriptor(),
        |s, _| s.routes.len(),
    );
    director.calculate_score();
    director
}

/// With a list reader, recreate asks the director for the coupling; without
/// one it runs full rounds.
fn ruin(sources: &[(usize, Vec<usize>)], cached: bool) -> ListRuinMove<VrpSolution, i32> {
    ListRuinMove::<VrpSolution, i32>::new_multi_source(
        sources
            .iter()
            .map(|(entity, positions)| (*entity, positions.iter().copied()))
            .collect(),
        entity_count,
        list_len,
        list_get,
        list_remove,
        list_insert,
        "stops",
        0,
    )
    .with_list_field(cached.then_some(no_index_list as ListField<VrpSolution>))
}

/// A small deterministic generator, so every case is reproducible.
pub(super) fn next(state: &mut u64) -> usize {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*state >> 33) as usize
}

#[test]
fn independent_recreate_places_exactly_what_full_rounds_place() {
    assert_eq!(
        director_for(&[vec![1]]).edit_coupling(0, no_index_list),
        EditCoupling::Independent
    );
    let mut state = 17u64;
    for _ in 0..300 {
        let owner_count = 2 + next(&mut state) % 4;
        let mut routes = vec![Vec::new(); owner_count];
        for stop in 0..(4 + next(&mut state) % 14) as i32 {
            routes[next(&mut state) % owner_count].push(stop * 7 % 23);
        }
        let mut sources = Vec::new();
        for (owner, stops) in routes.iter().enumerate() {
            let positions: Vec<usize> = (0..stops.len())
                .filter(|_| next(&mut state).is_multiple_of(3))
                .collect();
            if !positions.is_empty() {
                sources.push((owner, positions));
            }
        }
        if sources.is_empty() {
            continue;
        }

        let mut full = director_for(&routes);
        let mut cached = director_for(&routes);
        let full_undo = ruin(&sources, false).do_move(&mut full);
        let cached_undo = ruin(&sources, true).do_move(&mut cached);
        let placed = |director: &ScoreDirector<VrpSolution, RouteLocalCost>| {
            director
                .working_solution()
                .routes
                .iter()
                .map(|route| route.stops.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            placed(&cached),
            placed(&full),
            "routes {routes:?} sources {sources:?}"
        );
        assert_eq!(cached.calculate_score(), full.calculate_score());

        ruin(&sources, true).undo_move(&mut cached, cached_undo);
        ruin(&sources, false).undo_move(&mut full, full_undo);
        assert_eq!(placed(&cached), routes);
        assert_eq!(placed(&full), routes);
    }
}

#[test]
fn unaffected_recreate_trials_only_the_first_eligible_empty_owner() {
    fn insert(solution: &mut VrpSolution, owner: usize, position: usize, stop: i32) {
        assert_ne!(owner, 2, "later interchangeable empty owner was trialed");
        list_insert(solution, owner, position, stop);
    }

    let plan = VrpSolution {
        routes: vec![
            Route {
                stops: vec![],
                pinned: true,
            },
            Route {
                stops: vec![],
                pinned: false,
            },
            Route {
                stops: vec![],
                pinned: false,
            },
            Route {
                stops: vec![7],
                pinned: false,
            },
        ],
        score: None,
    };
    let mut director = ScoreDirector::simple(plan, solution_descriptor(), |s, _| s.routes.len());
    assert_eq!(
        director.edit_coupling(0, no_index_list),
        EditCoupling::Unaffected
    );
    let mov = ListRuinMove::<VrpSolution, i32>::new_multi_source(
        [(3, [0usize].into_iter())].into_iter().collect(),
        entity_count,
        list_len,
        list_get,
        list_remove,
        insert,
        "stops",
        0,
    )
    .with_list_field(Some(no_index_list));
    let undo = mov.do_move(&mut director);
    assert_eq!(director.working_solution().routes[1].stops, [7]);
    mov.undo_move(&mut director, undo);
    assert_eq!(director.working_solution().routes[3].stops, [7]);
}

#[test]
fn cached_insertion_may_cross_the_full_score_range() {
    fn cost(solution: &VrpSolution) -> SoftScore {
        SoftScore::of(if solution.routes[1].stops.contains(&7) {
            i64::MAX
        } else {
            -i64::MAX
        })
    }
    for cached in [false, true] {
        let mut d = director_with_cost(&[vec![7, 9], vec![]], cost);
        let m = ruin(&[(0, vec![0, 1])], cached);
        let undo = m.do_move(&mut d);
        assert_eq!(d.working_solution().routes[1].stops, [7]);
        assert_eq!(d.working_solution().routes[0].stops, [9]);
        assert_eq!(d.calculate_score(), SoftScore::of(i64::MAX));
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes[0].stops, [7, 9]);
        assert_eq!(d.calculate_score(), SoftScore::of(-i64::MAX));
    }
}
