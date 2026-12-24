//! Per-route shadows on a list variable whose elements come from a
//! `#[planning_list_element_collection]`.

use solverforge::{Analyzable, SolverConfig};

#[path = "list_route_totals/domain/mod.rs"]
mod domain;

use domain::{build_plan, Plan, DEMANDS};

const CONFIG: &str = r#"
environment_mode = "full_assert"
random_seed = 1

[termination]
step_count_limit = 50
"#;

fn assert_totals(plan: &Plan) {
    for route in &plan.routes {
        assert_eq!(route.distance, plan.route_distance(route.id));
        let load: i64 = route
            .visits
            .iter()
            .map(|&visit| i64::from(DEMANDS[visit]))
            .sum();
        assert_eq!(route.load, load);
    }
}

#[test]
fn route_totals_follow_the_visits_of_a_cvrp_route() {
    let config = SolverConfig::from_toml_str(CONFIG).expect("the test config parses");
    let solved = build_plan().solve_with_config(config).expect("solves");

    let mut visits: Vec<usize> = solved
        .routes
        .iter()
        .flat_map(|route| route.visits.iter().copied())
        .collect();
    visits.sort_unstable();
    assert_eq!(visits, [1, 2, 3, 4]);
    assert_totals(&solved);
    assert!(solved.routes.iter().any(|route| route.distance > 0));
    assert_eq!(solved.score, Some(solved.analyze().score));
}
