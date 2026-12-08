use super::cached_recreate::next;
use super::*;
use crate::heuristic::r#move::list_kernel::RecreateDestinations;

fn route_cost(solution: &VrpSolution) -> SoftScore {
    let mut cost = 0i64;
    for (owner, route) in solution.routes.iter().enumerate() {
        let gaps: i64 = route
            .stops
            .windows(2)
            .map(|pair| i64::from((pair[0] - pair[1]).abs()))
            .sum();
        let first = route
            .stops
            .first()
            .map_or(0, |&stop| i64::from(stop) * owner as i64);
        cost += gaps + (route.stops.len() as i64).pow(2) + first;
    }
    SoftScore::of(-cost)
}

fn director_for(routes: &[Vec<i32>]) -> ScoreDirector<VrpSolution, RouteScoreConstraint> {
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
        RouteScoreConstraint::new(route_cost),
        solution_descriptor(),
        |s, _| s.routes.len(),
    );
    director.calculate_score();
    director
}

fn ruin(sources: &[(usize, Vec<usize>)]) -> ListRuinMove<VrpSolution, i32> {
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
}

fn routes_of(director: &ScoreDirector<VrpSolution, RouteScoreConstraint>) -> Vec<Vec<i32>> {
    director
        .working_solution()
        .routes
        .iter()
        .map(|route| route.stops.clone())
        .collect()
}

/// Random fleets with empty lists and random ruins: listing every owner
/// places exactly what exhaustive recreate places; listing some owners
/// leaves every unlisted non-empty list untouched. Scores match a fresh
/// evaluation and undo restores the lists in both cases.
#[test]
fn nearby_recreate_keeps_to_its_owners_and_equals_exhaustive_over_every_owner() {
    let mut state = 29u64;
    for _ in 0..300 {
        let owner_count = 3 + next(&mut state) % 5;
        let mut routes = vec![Vec::new(); owner_count];
        for stop in 0..(4 + next(&mut state) % 14) as i32 {
            routes[next(&mut state) % (owner_count - 1)].push(stop * 7 % 23);
        }
        let Some(source) = (0..owner_count).find(|&owner| routes[owner].len() > 1) else {
            continue;
        };
        let positions: Vec<usize> = (0..routes[source].len())
            .filter(|_| next(&mut state).is_multiple_of(2))
            .collect();
        if positions.is_empty() {
            continue;
        }
        let sources = vec![(source, positions)];

        let mut exhaustive = director_for(&routes);
        let undo = ruin(&sources).do_move(&mut exhaustive);
        let mut every = director_for(&routes);
        let every_owner =
            ruin(&sources).with_recreate_destinations(RecreateDestinations::nearby(0..owner_count));
        let every_undo = every_owner.do_move(&mut every);
        assert_eq!(
            routes_of(&every),
            routes_of(&exhaustive),
            "{routes:?} {sources:?}"
        );
        assert_eq!(every.calculate_score(), exhaustive.calculate_score());
        every_owner.undo_move(&mut every, every_undo);
        ruin(&sources).undo_move(&mut exhaustive, undo);
        assert_eq!(routes_of(&every), routes);

        let listed: Vec<usize> = (0..owner_count)
            .filter(|&owner| owner == source || next(&mut state).is_multiple_of(2))
            .collect();
        let first_empty = (0..owner_count).find(|&owner| routes[owner].is_empty());
        let mut nearby = director_for(&routes);
        let nearby_ruin = ruin(&sources)
            .with_recreate_destinations(RecreateDestinations::nearby(listed.iter().copied()));
        let nearby_undo = nearby_ruin.do_move(&mut nearby);
        let after = routes_of(&nearby);
        for owner in 0..owner_count {
            if !listed.contains(&owner) && Some(owner) != first_empty {
                assert_eq!(after[owner], routes[owner], "unlisted list {owner} changed");
            }
        }
        assert_eq!(
            nearby.calculate_score(),
            route_cost(nearby.working_solution()),
            "incremental score matches a fresh evaluation"
        );
        nearby_ruin.undo_move(&mut nearby, nearby_undo);
        assert_eq!(routes_of(&nearby), routes);
        assert_eq!(
            nearby.calculate_score(),
            route_cost(nearby.working_solution())
        );
    }
}

/// A listed pinned list is never trialed: `list_insert` panics on one.
#[test]
fn nearby_recreate_skips_a_listed_pinned_list() {
    let solution = VrpSolution {
        routes: vec![
            Route {
                stops: vec![1, 2, 3],
                pinned: false,
            },
            Route {
                stops: vec![4],
                pinned: true,
            },
            Route {
                stops: vec![5],
                pinned: false,
            },
        ],
        score: None,
    };
    let mut director =
        ScoreDirector::simple(solution, solution_descriptor(), |s, _| s.routes.len());
    let mov =
        ruin(&[(0, vec![1])]).with_recreate_destinations(RecreateDestinations::nearby([0, 1, 2]));
    let undo = mov.do_move(&mut director);
    assert_eq!(director.working_solution().routes[1].stops, vec![4]);
    mov.undo_move(&mut director, undo);
    assert_eq!(director.working_solution().routes[0].stops, vec![1, 2, 3]);
}
