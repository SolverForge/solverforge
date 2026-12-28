use solverforge::prelude::*;
use solverforge::stream::ConstraintFactory;

use crate::{Route, Visit};

/// Routes and visits for the variable-order test.
#[planning_solution(constraints = "constraints", config = "solver_config")]
pub struct Plan {
    /// Configuration for this solve.
    pub solver_toml: String,

    /// Routes the solver plans.
    #[planning_entity_collection]
    pub routes: Vec<Route>,

    /// Visits the routes may take.
    #[problem_fact_collection]
    pub visits: Vec<Visit>,

    /// The plan's score.
    #[planning_score]
    pub score: Option<HardSoftScore>,
}

fn solver_config(plan: &Plan, _: solverforge::SolverConfig) -> solverforge::SolverConfig {
    solverforge::SolverConfig::from_toml_str(&plan.solver_toml).unwrap()
}

fn constraints() -> impl ConstraintSet<Plan, HardSoftScore> {
    (ConstraintFactory::<Plan, HardSoftScore>::new()
        .for_each(Plan::routes())
        .filter(|route: &Route| route.first_visit.is_none())
        .penalize(HardSoftScore::of(1, 0))
        .named("missing first visit"),)
}
