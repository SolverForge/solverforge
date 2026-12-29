//! Under `full_assert`, list moves that carry customers between routes and
//! ruin-and-recreate trials keep a parent-child existence constraint equal to
//! a fresh score after every calculation: a route retracted before its list
//! changes and inserted after publishes exactly the membership its change
//! flips.

use solverforge::SolverConfig;

#[path = "list_clarke_wright_publication/domain/mod.rs"]
mod domain;

use domain::{build_plan, PublicationPlan};

const CONFIG: &str = r#"
environment_mode = "full_assert"
random_seed = 7

[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "list_round_robin"
entity_class = "Route"
variable_name = "visits"

[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 120
[phases.acceptor]
type = "late_acceptance"
late_acceptance_size = 20
[phases.move_selector]
type = "union_move_selector"
selection_order = "rotating_round_robin"

[[phases.move_selector.selectors]]
type = "list_change_move_selector"
entity_class = "Route"
variable_name = "visits"

[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
entity_class = "Route"
variable_name = "visits"

[[phases.move_selector.selectors]]
type = "k_opt_move_selector"
k = 2
min_segment_len = 1
max_nearby = 6
entity_class = "Route"
variable_name = "visits"

[[phases.move_selector.selectors]]
type = "list_ruin_move_selector"
min_ruin_count = 2
max_ruin_count = 4
moves_per_step = 4
entity_class = "Route"
variable_name = "visits"
"#;

#[test]
fn parent_child_existence_matches_fresh_scores_through_list_moves() {
    check(CONFIG);
}

#[test]
fn wide_fixed_weights_reach_static_and_adaptive_union_schedulers() {
    for (policy, order) in [
        ("static", "random"),
        ("static", "stratified_random"),
        ("adaptive", "stratified_random"),
    ] {
        let config = CONFIG
            .replace(
                "[phases.termination]",
                &format!(
                    r#"search_policy = "{policy}"
[phases.termination]"#
                ),
            )
            .replace(
                r#"selection_order = "rotating_round_robin""#,
                &format!(
                    r#"selection_order = "{order}"
weighting = "fixed"
weights = [4611686018427387904, 4611686018427387905, 9223372036854775807, 0]"#
                ),
            );
        assert!(config.contains("weights ="));
        check(&config);
    }
}

fn check(input: &str) {
    let plan: PublicationPlan = build_plan(12, 10);
    let config = SolverConfig::from_toml_str(input).expect("the test config parses");
    let solved = plan
        .solve_with_config(config)
        .expect("full_assert finds no score drift");
    let assigned: usize = solved.routes.iter().map(|route| route.visits.len()).sum();
    assert_eq!(assigned, 12);
    assert_eq!(
        solved.score.expect("the solved plan is scored").hard(),
        0,
        "every customer stays assigned"
    );
}
