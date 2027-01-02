//! A solve on the compiled runtime reports the policy it actually ran in its
//! final telemetry, whether or not candidate tracing is enabled.

use solverforge::{CandidateTracePhasePlan, SolverEvent, SolverManager, SolverTelemetry};

#[path = "list_cvrp_k_opt_time_window/domain/mod.rs"]
mod domain;

use domain::{build_plan, Plan};

const DEFAULT_POLICY_SOLVER_TOML: &str = "\
environment_mode = \"reproducible\"
random_seed = 7

[termination]
step_count_limit = 20
";

fn completed_telemetry(solver_toml: &'static str) -> SolverTelemetry {
    completed_with_detail(solver_toml).0
}

fn completed_with_detail(
    solver_toml: &'static str,
) -> (
    SolverTelemetry,
    Option<solverforge::CandidateTraceTelemetry>,
    Plan,
) {
    static MANAGER: SolverManager<Plan> = SolverManager::new();

    let mut plan = build_plan();
    plan.routes[0].visits.clear();
    plan.solver_toml = solver_toml;
    let (job_id, mut receiver) = MANAGER.solve(plan).expect("solve should start");
    let (telemetry, solution) = loop {
        match receiver
            .blocking_recv()
            .expect("event stream should reach a terminal event")
        {
            SolverEvent::Completed { metadata, solution } => break (metadata.telemetry, solution),
            SolverEvent::Failed { error, .. } => panic!("solve unexpectedly failed: {error}"),
            SolverEvent::Cancelled { metadata } => {
                panic!("solve was cancelled: {:?}", metadata.terminal_reason)
            }
            _ => {}
        }
    };
    let detail = MANAGER.get_telemetry_detail(job_id).unwrap();
    assert!(telemetry.candidate_trace.is_none());
    MANAGER
        .delete(job_id)
        .expect("completed job should delete cleanly");
    (telemetry, detail.candidate_trace, solution)
}

#[test]
fn each_local_search_phase_owns_its_default_selector() {
    const DEFAULT: &str = r#"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 20
"#;
    const EXPLICIT: &str = r#"
[phases.move_selector]
type = "list_change_move_selector"
"#;
    for (first, second) in [("", ""), (EXPLICIT, ""), ("", EXPLICIT)] {
        let config = format!(
            r#"random_seed = 7
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "list_cheapest_insertion"
{DEFAULT}{first}{DEFAULT}{second}"#
        );
        let telemetry = completed_telemetry(Box::leak(config.into_boxed_str()));
        let steps: Vec<_> = telemetry
            .phases
            .iter()
            .filter(|phase| phase.phase_type == "Local Search")
            .map(|phase| {
                assert!(phase.moves_evaluated > 0);
                phase.step_count
            })
            .collect();
        assert_eq!(steps, [20, 20]);
    }
}

fn find<'a>(plan: &'a CandidateTracePhasePlan, kind: &str) -> Option<&'a CandidateTracePhasePlan> {
    if plan.kind == kind {
        return Some(plan);
    }
    plan.children.iter().find_map(|child| find(child, kind))
}

fn attribute<'a>(plan: &'a CandidateTracePhasePlan, key: &str) -> &'a str {
    plan.attributes
        .iter()
        .find(|attribute| attribute.key == key)
        .unwrap_or_else(|| panic!("{} has no {key} attribute", plan.kind))
        .value
        .as_str()
}

#[test]
fn final_telemetry_names_the_default_construction_and_why() {
    let telemetry = completed_telemetry(DEFAULT_POLICY_SOLVER_TOML);
    assert!(
        telemetry.candidate_trace.is_none(),
        "the policy must not depend on candidate tracing"
    );
    let plan = telemetry
        .resolved_phase_plan
        .expect("a completed compiled solve reports its resolved plan");
    assert!(plan.is_complete(), "{plan:#?}");

    let construction = find(&plan, "solverforge.runtime.construction.clarke_wright")
        .unwrap_or_else(|| panic!("default construction ran Clarke-Wright: {plan:#?}"));
    assert_eq!(attribute(construction, "reason"), "savings_hooks_declared");
    assert_eq!(attribute(construction, "construction_ordering"), "static");
    assert_eq!(
        attribute(construction, "construction_ordering_reason"),
        "not_qualified"
    );

    let local_search = find(&plan, "solverforge.runtime.default_local_search")
        .unwrap_or_else(|| panic!("default local search is reported: {plan:#?}"));
    assert_eq!(attribute(local_search, "acceptor"), "late_acceptance");
    assert_eq!(attribute(local_search, "forager_accepted_count_limit"), "4");
    assert_eq!(
        attribute(local_search, "weighting"),
        "fixed:[4, 4, 4, 4, 4, 4, 1]"
    );
    assert_eq!(
        attribute(local_search, "selection_order"),
        "stratified_random"
    );
}

const EXPLICIT_PREFIX: &str = "\
environment_mode = \"reproducible\"
random_seed = 7

[termination]
step_count_limit = 20

[[phases]]
type = \"construction_heuristic\"
construction_heuristic_type = \"list_cheapest_insertion\"

[[phases]]
type = \"local_search\"
";

fn explicit_local_search(forager: &str) -> &'static str {
    Box::leak(format!("{EXPLICIT_PREFIX}{forager}").into_boxed_str())
}

fn explicit_local_search_plan(forager: &str) -> CandidateTracePhasePlan {
    let plan = completed_telemetry(explicit_local_search(forager))
        .resolved_phase_plan
        .expect("a completed compiled solve reports its resolved plan");
    find(&plan, "solverforge.runtime.local_search.acceptor_forager")
        .unwrap_or_else(|| panic!("explicit local search is reported: {plan:#?}"))
        .clone()
}

#[test]
fn an_omitted_forager_inherits_the_default_policy() {
    let local_search = explicit_local_search_plan("");
    assert_eq!(
        attribute(&local_search, "selector_eligibility"),
        "root=eligible"
    );
    assert_eq!(
        attribute(&local_search, "forager"),
        "default:AcceptedCount { limit: 4 }"
    );
    assert_eq!(
        attribute(&local_search, "forager_accepted_count_limit"),
        "4"
    );
}

#[test]
fn an_explicit_accepted_count_forager_without_a_limit_takes_one() {
    let local_search =
        explicit_local_search_plan("\n[phases.forager]\ntype = \"accepted_count\"\n");
    assert!(
        attribute(&local_search, "forager").starts_with("configured:AcceptedCount"),
        "{local_search:#?}"
    );
    assert_eq!(
        attribute(&local_search, "forager_accepted_count_limit"),
        "1"
    );
}

#[test]
fn an_implicit_tabu_forager_has_no_accepted_count_horizon() {
    let local_search = explicit_local_search_plan(
        "\n[phases.acceptor]\ntype = \"tabu_search\"\nentity_tabu_size = 3\n",
    );
    assert_eq!(
        attribute(&local_search, "forager_accepted_count_limit"),
        "none"
    );
}

#[test]
fn variable_neighborhood_descent_has_no_accepted_count_horizon() {
    let local_search = completed_telemetry(explicit_local_search(
        "local_search_type = \"variable_neighborhood_descent\"\n\n\
         [[phases.neighborhoods]]\ntype = \"list_change_move_selector\"\n",
    ))
    .resolved_phase_plan
    .unwrap();
    let local_search = find(
        &local_search,
        "solverforge.runtime.local_search.variable_neighborhood_descent",
    )
    .unwrap();
    assert_eq!(attribute(local_search, "selector_count"), "1");
    assert!(local_search
        .attributes
        .iter()
        .all(|a| !matches!(a.key.as_str(), "acceptor" | "forager")));
    assert_eq!(
        attribute(local_search, "forager_accepted_count_limit"),
        "none"
    );
}

#[test]
fn explicit_phase_reports_resolved_union_settings() {
    let default = explicit_local_search_plan("");
    assert_eq!(attribute(&default, "selection_order"), "stratified_random");
    assert_eq!(
        attribute(&default, "weighting"),
        "fixed:[4, 4, 4, 4, 4, 4, 1]"
    );
    assert_eq!(attribute(&default, "selector_count"), "7");
    for (settings, order, weighting) in [
        ("", "stratified_random", "equal"),
        (
            r#"weighting = "candidate_count""#,
            "stratified_random",
            "candidate_count",
        ),
        (
            r#"selection_order = "rotating_round_robin""#,
            "rotating_round_robin",
            "equal",
        ),
        (
            "weighting = \"fixed\"\nweights = [2, 1]",
            "stratified_random",
            "fixed:[2, 1]",
        ),
    ] {
        let plan = explicit_local_search_plan(&format!(
            r#"
[phases.move_selector]
type = "union_move_selector"
{settings}
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
"#
        ));
        assert_eq!(attribute(&plan, "selector_count"), "2");
        assert_eq!(attribute(&plan, "selection_order"), order);
        assert_eq!(attribute(&plan, "weighting"), weighting);
    }
}

#[test]
fn adaptive_phase_rejects_rotating_round_robin() {
    let text = explicit_local_search(
        r#"
search_policy = "adaptive"
[phases.move_selector]
type = "union_move_selector"
selection_order = "rotating_round_robin"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
"#,
    );
    let config = solverforge::SolverConfig::from_toml_str(text).unwrap();
    let error = build_plan().solve_with_config(config).unwrap_err();
    assert!(error.to_string().contains("stratified_random"), "{error}");
}

#[test]
fn only_the_enabled_nested_union_can_learn() {
    let config = explicit_local_search(
        r#"
search_policy = "adaptive"
[phases.move_selector]
type = "union_move_selector"
weighting = "fixed"
weights = [0, 1]
[[phases.move_selector.selectors]]
type = "union_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors]]
type = "limited_neighborhood"
selected_count_limit = 10
[phases.move_selector.selectors.selector]
type = "union_move_selector"
[[phases.move_selector.selectors.selector.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors.selector.selectors]]
type = "list_swap_move_selector"
[candidate_trace]
max_entries = 128
"#,
    );
    let (telemetry, detail, _) = completed_with_detail(config);
    let plan = telemetry.resolved_phase_plan.unwrap();
    let search = find(&plan, "solverforge.runtime.local_search.acceptor_forager").unwrap();
    assert_eq!(attribute(search, "search_policy"), "adaptive");
    assert_eq!(
        attribute(search, "selector_eligibility"),
        "root=enabled_count;root[0]=zero_weight;root[1].selector=eligible"
    );
    let trace = detail.unwrap();
    let learned: Vec<_> = trace
        .search_choices()
        .filter(|row| row.final_share.is_some())
        .collect();
    assert_eq!(learned.len(), 2);
    assert_eq!(learned[0].node, learned[1].node);
    assert!(learned.iter().all(|row| row.attempts > 0));
}

#[test]
fn first_use_override_and_static_replay() {
    use solverforge::{CandidateTraceConfig, MoveThreadCount, SearchPolicy, SolverConfig};
    let mut examples = include_str!("../../../docs/running-solves.md")
        .split_once("### Choosing and checking a search policy")
        .unwrap()
        .1
        .split("```toml\n")
        .skip(1)
        .map(|block| block.split_once("```").unwrap().0);
    let limit = examples.next().unwrap();
    let replay = examples.next().unwrap();
    let adaptive: &str =
        Box::leak(format!("search_policy = \"adaptive\"\n{limit}").into_boxed_str());
    let mut baseline = None;
    for (text, requested, mode, reason) in [
        (limit, None, "static", "not_qualified"),
        (
            adaptive,
            Some(SearchPolicy::Adaptive),
            "adaptive",
            "solver_request",
        ),
        (
            replay,
            Some(SearchPolicy::Static),
            "static",
            "solver_request",
        ),
    ] {
        let mut config = SolverConfig::from_toml_str(text).unwrap();
        assert_eq!(config.search_policy, requested);
        if requested == Some(SearchPolicy::Static) {
            assert_eq!(config.random_seed, Some(7));
            assert_eq!(config.move_thread_count, MoveThreadCount::None);
        }
        let canonical = config.canonical_toml();
        assert_eq!(
            SolverConfig::from_toml_str(&canonical)
                .unwrap()
                .canonical_toml(),
            canonical
        );
        let plan = completed_telemetry(text).resolved_phase_plan.unwrap();
        let search = find(&plan, "solverforge.runtime.default_local_search").unwrap();
        assert_eq!(attribute(search, "search_policy"), mode);
        assert_eq!(attribute(search, "search_policy_reason"), reason);
        config.random_seed = Some(7);
        config.move_thread_count = MoveThreadCount::None;
        config.candidate_trace = Some(CandidateTraceConfig::new(4096usize.try_into().unwrap()));
        let traced = Box::leak(config.canonical_toml().into_boxed_str());
        let trace = completed_with_detail(traced).1.unwrap();
        assert!(!trace.truncated);
        assert!(trace.total_pulls > 0);
        match requested {
            None => baseline = Some(trace.pulls),
            Some(SearchPolicy::Static) => assert_eq!(baseline.as_ref().unwrap(), &trace.pulls),
            Some(SearchPolicy::Adaptive) => {
                assert!(trace.search_choices().any(|row| row.final_share.is_some()))
            }
        }
    }
    assert!(SolverConfig::from_toml_str("search_polcy = \"adaptive\"").is_err());
}

#[path = "resolved_policy_telemetry/activation.rs"]
mod activation;

#[path = "resolved_policy_telemetry/choices.rs"]
mod choices;

#[path = "resolved_policy_telemetry/examples.rs"]
mod examples;
