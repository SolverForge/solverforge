use solverforge::prelude::*;
use solverforge::stream::joiner::equal_bi;
use solverforge::stream::ConstraintFactory;
use solverforge::SolverConfig;

use super::{CapacityRoute, Stop};

/// A routing model whose only hard costs are unrouted stops and stops past a
/// route's capacity, so first-fit owner choice is observable in the score.
#[planning_solution(constraints = "constraints", config = "solver_config")]
pub struct CapacityPlan {
    #[planning_entity_collection]
    pub routes: Vec<CapacityRoute>,

    #[problem_fact_collection]
    pub stops: Vec<Stop>,

    #[planning_list_element_collection(owner = "routes")]
    pub stop_values: Vec<usize>,

    #[planning_score]
    pub score: Option<HardSoftScore>,

    /// Whether every stop is pinned to route 1.
    pub fixed_to_route_one: bool,
}

impl CapacityPlan {
    /// `routes` empty routes with the given hard stop limit; `prefill` puts
    /// the first 12 stops on route 0 before solving, and `fixed_to_route_one`
    /// pins every stop to route 1.
    pub fn new(
        stops: usize,
        routes: usize,
        capacity: i64,
        prefill: bool,
        fixed_to_route_one: bool,
    ) -> Self {
        let mut route_list: Vec<CapacityRoute> = (0..routes)
            .map(|id| CapacityRoute {
                id,
                capacity,
                visits: Vec::new(),
            })
            .collect();
        if prefill {
            route_list[0].visits = (0..12).collect();
        }
        Self {
            routes: route_list,
            stops: (0..stops).map(|id| Stop { id }).collect(),
            stop_values: (0..stops).collect(),
            score: None,
            fixed_to_route_one,
        }
    }
}

fn constraints() -> impl ConstraintSet<CapacityPlan, HardSoftScore> {
    (
        ConstraintFactory::<CapacityPlan, HardSoftScore>::new()
            .for_each(CapacityPlan::stops())
            .if_not_exists((
                ConstraintFactory::<CapacityPlan, HardSoftScore>::new()
                    .for_each(CapacityPlan::routes())
                    .flattened(|route: &CapacityRoute| &route.visits),
                equal_bi(|stop: &Stop| stop.id, |covered: &usize| *covered),
            ))
            .penalize(HardSoftScore::ONE_HARD)
            .named("unrouted stop"),
        ConstraintFactory::<CapacityPlan, HardSoftScore>::new()
            .for_each(CapacityPlan::routes())
            .penalize(|route: &CapacityRoute| {
                HardSoftScore::of_hard((route.visits.len() as i64 - route.capacity).max(0))
            })
            .named("capacity"),
    )
}

fn solver_config(_plan: &CapacityPlan, _base: SolverConfig) -> SolverConfig {
    SolverConfig::from_toml_str(crate::FIRST_FIT_TOML).expect("the construction config parses")
}
