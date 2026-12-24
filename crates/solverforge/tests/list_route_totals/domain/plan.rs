use solverforge::cvrp::{EuclideanMetric, ProblemData, RouteMetric, VrpSolution};
use solverforge::prelude::*;

use super::Route;

/// Demand of each location; the depot is location 0.
pub const DEMANDS: [i32; 5] = [0, 2, 1, 1, 2];

/// A stock CVRP model that keeps each route's distance and load on the route.
#[planning_solution(constraints = "constraints")]
#[shadow_variable_updates(
    list_owner = "routes",
    entity_compute = "distance:route_distance",
    post_update_listener = "refresh_load"
)]
pub struct Plan {
    /// Capacity, demands and distances of every vehicle.
    pub routing: ProblemData<EuclideanMetric>,

    /// The locations to visit.
    #[planning_list_element_collection(owner = "routes")]
    pub locations: Vec<usize>,

    /// The routes.
    #[planning_entity_collection]
    pub routes: Vec<Route>,

    /// The plan's score.
    #[planning_score]
    pub score: Option<HardSoftScore>,
}

impl Plan {
    /// Distance of a route, from depot to depot.
    pub fn route_distance(&self, route: usize) -> i64 {
        let mut previous = self.routing.depot;
        let mut total = 0;
        for &stop in self.routes[route].visits.iter().chain([&self.routing.depot]) {
            total += self
                .routing
                .metric
                .distance(previous, stop)
                .expect("every location has a coordinate");
            previous = stop;
        }
        total
    }

    /// Recomputes a route's load.
    pub fn refresh_load(&mut self, route: usize) {
        let route = &mut self.routes[route];
        route.load = route
            .visits
            .iter()
            .map(|&stop| i64::from(self.routing.demands[stop]))
            .sum();
    }
}

impl VrpSolution for Plan {
    type Metric = EuclideanMetric;

    fn vehicle_data(&self, _entity_idx: usize) -> Option<&ProblemData<EuclideanMetric>> {
        Some(&self.routing)
    }

    fn vehicle_visits(&self, entity_idx: usize) -> &[usize] {
        &self.routes[entity_idx].visits
    }

    fn vehicle_visits_mut(&mut self, entity_idx: usize) -> &mut Vec<usize> {
        &mut self.routes[entity_idx].visits
    }

    fn vehicle_count(&self) -> usize {
        self.routes.len()
    }
}

fn constraints() -> impl ConstraintSet<Plan, HardSoftScore> {
    (
        ConstraintFactory::<Plan, HardSoftScore>::new()
            .for_each(Plan::routes())
            .penalize(hard_weight(|route: &Route| {
                HardSoftScore::of_hard((route.load - 3).max(0))
            }))
            .named("capacity"),
        ConstraintFactory::<Plan, HardSoftScore>::new()
            .for_each(Plan::routes())
            .penalize(|route: &Route| HardSoftScore::of_soft(route.distance))
            .named("distance"),
    )
}

/// Two vehicles of capacity 3 and four stops around the depot.
pub fn build_plan() -> Plan {
    let coordinates = vec![(0.0, 0.0), (-3.0, 1.0), (5.0, 1.0), (-4.0, -1.0), (6.0, 0.0)];
    let locations = coordinates.len();
    Plan {
        routing: ProblemData {
            capacity: 3,
            depot: 0,
            demands: DEMANDS.to_vec(),
            metric: EuclideanMetric::new(coordinates, 1.0),
            time_windows: vec![(0, i64::MAX); locations],
            service_durations: vec![0; locations],
            vehicle_departure_time: 0,
        },
        locations: (1..locations).collect(),
        routes: (0..2)
            .map(|id| Route {
                id,
                visits: Vec::new(),
                distance: 0,
                load: 0,
            })
            .collect(),
        score: None,
    }
}
