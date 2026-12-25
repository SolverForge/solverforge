use solverforge::prelude::*;
use solverforge::stream::ConstraintFactory;
use solverforge::{MoveThreadCount, SolverConfig};

use super::{Route, Visit};

#[planning_solution(constraints = "define_constraints", config = "parallel_config")]
#[shadow_variable_updates(
    list_owner = "routes",
    inverse_field = "route",
    index_field = "index",
    previous_field = "previous",
    next_field = "next"
)]
pub struct RoutePlan {
    #[planning_entity_collection]
    pub routes: Vec<Route>,

    #[problem_fact_collection]
    pub visits: Vec<Visit>,

    #[planning_score]
    pub score: Option<HardSoftScore>,

    pub move_threads: usize,
    pub repair_only: bool,
    pub repair_depth: usize,
}

// The visit terms read only list shadows, so a director whose element rows
// lag their shadows scores every candidate wrong. Position-dependent costs
// make order inside a route matter as well as ownership, so list change,
// swap, sublist, reversal, and k-opt moves all compete.
fn define_constraints() -> impl ConstraintSet<RoutePlan, HardSoftScore> {
    (
        ConstraintFactory::<RoutePlan, HardSoftScore>::new()
            .for_each(RoutePlan::visits())
            .filter(|visit: &Visit| visit.route.is_none())
            .penalize(HardSoftScore::ONE_HARD)
            .named("unrouted visit"),
        ConstraintFactory::<RoutePlan, HardSoftScore>::new()
            .for_each(RoutePlan::visits())
            .filter(|visit: &Visit| visit.index.is_some())
            .penalize(|visit: &Visit| {
                let index = visit.index.unwrap_or_default() as i64;
                let route = visit.route.unwrap_or_default() as i64;
                HardSoftScore::of_soft((visit.demand * (index + 2) + route * 5) % 13)
            })
            .named("position cost"),
        ConstraintFactory::<RoutePlan, HardSoftScore>::new()
            .for_each(RoutePlan::visits())
            .filter(|visit: &Visit| visit.previous.is_some())
            .penalize(|visit: &Visit| {
                let previous = visit.previous.unwrap_or_default() as i64;
                HardSoftScore::of_soft((previous - visit.id as i64).abs() % 7)
            })
            .named("leg cost"),
        ConstraintFactory::<RoutePlan, HardSoftScore>::new()
            .for_each(RoutePlan::routes())
            .penalize(|route: &Route| HardSoftScore::of_soft((route.visits.len() as i64).pow(2)))
            .named("balance"),
        ConstraintFactory::<RoutePlan, HardSoftScore>::new()
            .for_each(RoutePlan::routes())
            .penalize(|route: &Route| {
                let occupancy = if route.occupancy_cost > 0 { !route.visits.is_empty() } else { route.visits.is_empty() };
                HardSoftScore::of_hard(route.occupancy_cost.abs() * (i64::from(occupancy) + 2 * (route.visits.len() % 2) as i64))
            })
            .named("occupancy and odd loads"),
    )
}

const PARALLEL_SOLVER_TOML: &str = r#"
random_seed = 11

[candidate_trace]
max_entries = 1_000_000

[[phases]]
type = "construction_heuristic"

[[phases]]
type = "local_search"

[phases.termination]
step_count_limit = 40
"#;

fn parallel_config(solution: &RoutePlan, _base: SolverConfig) -> SolverConfig {
    let mut text = PARALLEL_SOLVER_TOML.to_owned();
    if solution.routes.iter().any(|r| r.occupancy_cost != 0) {
        text.insert_str(0, "search_policy = \"adaptive\"\n");
    }
    if solution.repair_depth > 0 {
        text.insert_str(0, "search_policy = \"adaptive\"\nenvironment_mode = \"full_assert\"\n");
        text.push_str(r#"
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors]]
"#);
        let mut path = String::from("phases.move_selector.selectors");
        for _ in 0..solution.repair_depth {
            path.push_str(".selectors");
            text.push_str(&format!(r#"type = "cartesian_product_move_selector"
[[{path}]]
type = "list_swap_move_selector"
[[{path}]]
"#));
        }
        text.push_str(r#"type = "list_ruin_move_selector"
min_ruin_count = 2
max_ruin_count = 4
moves_per_step = 8
entity_class = "Route"
variable_name = "visits"
"#);
    } else if solution.repair_only {
        text.push_str(r#"
[phases.move_selector]
type = "list_ruin_move_selector"
min_ruin_count = 2
max_ruin_count = 4
moves_per_step = 45
entity_class = "Route"
variable_name = "visits"
"#);
    }
    let mut config = SolverConfig::from_toml_str(&text)
        .expect("parallel list local-search fixture config must parse");
    config.move_thread_count = MoveThreadCount::Count(
        std::num::NonZeroUsize::new(solution.move_threads).expect("a non-zero count"),
    );
    config
}
