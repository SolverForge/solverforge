use solverforge::prelude::*;
use solverforge::stream::ConstraintFactory;
use solverforge::SolverConfig;

use super::{SimpleRoute, Stop};

/// The same routing model without an unrouted-stop cost: only capacity is
/// hard, so inserting into a full route can never look free.
#[planning_solution(constraints = "constraints", config = "solver_config")]
pub struct BarePlan {
    #[planning_entity_collection]
    pub bare_routes: Vec<SimpleRoute>,

    #[problem_fact_collection]
    pub stops: Vec<Stop>,

    #[planning_list_element_collection(owner = "bare_routes")]
    pub stop_values: Vec<usize>,

    #[planning_score]
    pub score: Option<HardSoftScore>,
}

impl BarePlan {
    /// `routes` empty routes with the given hard stop limit.
    pub fn new(stops: usize, routes: usize, capacity: i64) -> Self {
        Self {
            bare_routes: (0..routes)
                .map(|id| SimpleRoute {
                    id,
                    capacity,
                    visits: Vec::new(),
                })
                .collect(),
            stops: (0..stops).map(|id| Stop { id }).collect(),
            stop_values: (0..stops).collect(),
            score: None,
        }
    }
}

fn constraints() -> impl ConstraintSet<BarePlan, HardSoftScore> {
    ConstraintFactory::<BarePlan, HardSoftScore>::new()
        .for_each(BarePlan::bare_routes())
        .penalize(|route: &SimpleRoute| {
            HardSoftScore::of_hard((route.visits.len() as i64 - route.capacity).max(0))
        })
        .named("capacity")
}

fn solver_config(_plan: &BarePlan, _base: SolverConfig) -> SolverConfig {
    SolverConfig::from_toml_str(super::capacity_plan::FIRST_FIT_TOML)
        .expect("the construction config parses")
}
