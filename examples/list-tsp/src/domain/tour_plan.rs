use solverforge::prelude::*;
use solverforge::stream::joiner::equal_bi;
use solverforge::stream::ConstraintFactory;

use super::{Route, Visit};

#[planning_solution(constraints = "define_constraints", solver_toml = "../../solver.toml")]
pub struct TourPlan {
    #[problem_fact_collection]
    pub visits: Vec<Visit>,

    #[planning_list_element_collection(owner = "routes")]
    pub visit_values: Vec<usize>,

    #[planning_entity_collection]
    pub routes: Vec<Route>,

    #[planning_score]
    pub score: Option<HardSoftScore>,
}

fn define_constraints() -> impl ConstraintSet<TourPlan, HardSoftScore> {
    let all_visits_assigned = ConstraintFactory::<TourPlan, HardSoftScore>::new()
        .for_each(TourPlan::visits())
        .if_not_exists((
            ConstraintFactory::<TourPlan, HardSoftScore>::new()
                .for_each(TourPlan::routes())
                .flattened(|route: &Route| &route.visits),
            equal_bi(|visit: &Visit| visit.id, |assigned: &usize| *assigned),
        ))
        .penalize(HardSoftScore::ONE_HARD)
        .named("All visits assigned");

    let tour_distance = ConstraintFactory::<TourPlan, HardSoftScore>::new()
        .for_each(TourPlan::routes())
        .penalize(|route: &Route| {
            // Stop zero is the depot. Each leg follows the street grid.
            const STOPS: [(i64, i64); 5] = [(0, 0), (5, 4), (0, 3), (6, 0), (2, 6)];
            let mut previous = STOPS[0];
            let mut distance = 0;
            for id in route.visits.iter().copied().chain([0]) {
                let next = STOPS[id];
                distance += (next.0 - previous.0).abs() + (next.1 - previous.1).abs();
                previous = next;
            }
            HardSoftScore::of_soft(distance)
        })
        .named("Round trip distance");

    (all_visits_assigned, tour_distance)
}
