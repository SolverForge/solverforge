use super::{attribute, completed_with_detail, find};

const EXPLICIT: &str = r#"
[phases.acceptor]
type = "simulated_annealing"
level_temperatures = [1.0, 1000.0]
[phases.forager]
type = "accepted_count"
limit = 4
[phases.move_selector]
type = "union_move_selector"
selection_order = "stratified_random"
weighting = "fixed"
weights = [1, 1]
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
"#;

fn config(solver: &str, phase: &str, decisions: &str) -> &'static str {
    Box::leak(
        format!(
            r#"
random_seed = 7
move_thread_count = "none"
{solver}
[candidate_trace]
max_entries = 16384
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "list_cheapest_insertion"
[[phases]]
type = "local_search"
{phase}
[phases.termination]
step_count_limit = 8
{decisions}"#
        )
        .into_boxed_str(),
    )
}

#[test]
fn solver_and_phase_requests_resolve_to_the_same_decisions() {
    const ADAPTIVE: &str = r#"search_policy = "adaptive""#;
    const STATIC: &str = r#"search_policy = "static""#;

    for decisions in ["", EXPLICIT] {
        let run = |solver, phase, mode: &str, reason: &str| {
            let (telemetry, detail, best) = completed_with_detail(config(solver, phase, decisions));
            let plan = telemetry.resolved_phase_plan.unwrap();
            let mut search = find(&plan, "solverforge.runtime.local_search.acceptor_forager")
                .unwrap()
                .clone();
            assert_eq!(attribute(&search, "search_policy"), mode);
            assert_eq!(attribute(&search, "search_policy_reason"), reason);
            assert_eq!(attribute(&search, "selector_eligibility"), "root=eligible");
            if decisions.is_empty() {
                assert!(attribute(&search, "acceptor").starts_with("default:"));
                assert!(attribute(&search, "forager").starts_with("default:"));
            } else {
                let acceptor = attribute(&search, "acceptor");
                assert!(acceptor.starts_with("configured:SimulatedAnnealing("));
                assert!(acceptor.contains("[1.0, 1000.0]"), "{acceptor}");
                assert!(attribute(&search, "forager").starts_with("configured:AcceptedCount("));
                assert_eq!(attribute(&search, "forager_accepted_count_limit"), "4");
                assert_eq!(attribute(&search, "selection_order"), "stratified_random");
                assert_eq!(attribute(&search, "weighting"), "fixed:[1, 1]");
            }
            // The reason names the scope of the request; all else must match.
            search
                .attributes
                .retain(|attribute| attribute.key != "search_policy_reason");

            let trace = detail.unwrap();
            assert!(!trace.truncated);
            let choices: Vec<_> = trace.search_choices().collect();
            assert_eq!(
                choices.iter().any(|row| row.final_share.is_some()),
                mode == "adaptive"
            );
            (
                search,
                choices,
                trace.pulls,
                telemetry.applied_move_trace,
                best.routes[0].visits.clone(),
                best.score,
            )
        };
        let solver = run(ADAPTIVE, "", "adaptive", "solver_request");
        if !decisions.is_empty() {
            // The learned shares change a turn, so the runs compared here adapt.
            assert!(solver.1.iter().any(|row| row.redirect.is_some()));
            assert!(solver.1.iter().any(|row| row.commits > 0));
        }
        assert_eq!(solver, run("", ADAPTIVE, "adaptive", "phase_request"));
        assert_eq!(solver, run(STATIC, ADAPTIVE, "adaptive", "phase_request"));

        let frozen = run(STATIC, "", "static", "solver_request");
        // A solver-wide adaptive request whose only search opts out is rejected,
        // so the phase request is checked on its own.
        for (solver, phase, reason) in [("", "", "not_qualified"), ("", STATIC, "phase_request")] {
            let replay = run(solver, phase, "static", reason);
            assert_eq!((&frozen.1, &frozen.2), (&replay.1, &replay.2));
            assert_eq!((&frozen.4, &frozen.5), (&replay.4, &replay.5));
        }
    }
}
