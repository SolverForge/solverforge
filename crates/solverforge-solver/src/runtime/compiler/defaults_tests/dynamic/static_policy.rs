use super::*;
use crate::__bench::CompiledRuntimeRunner;
use crate::phase::Phase;
use crate::scope::SolverScope;
use crate::stats::{CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan};
use solverforge_config::{MoveThreadCount, SearchPolicy, TerminationConfig};
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

fn attribute<'a>(node: &'a CandidateTracePhasePlan, key: &str) -> &'a str {
    &node.attributes.iter().find(|a| a.key == key).unwrap().value
}

fn run(model: Model, plan: Plan, phases: &str) -> CandidateTracePhasePlan {
    let mut config = SolverConfig::from_toml_str(phases).unwrap();
    config.random_seed = Some(11);
    config.search_policy = Some(SearchPolicy::Static);
    config.move_thread_count = MoveThreadCount::None;
    config.termination = Some(TerminationConfig {
        step_count_limit: Some(12),
        ..Default::default()
    });
    let context = SearchContext::new(descriptor(), model, config.resolved_random_seed()).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut config, context).unwrap();
    let balance = IncrementalUniConstraint::new(
        ConstraintRef::new("", "balance"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.routes.as_slice()) as fn(&Plan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, _: &Vec<usize>| true,
        |route: &Vec<usize>| SoftScore::of(route.len().pow(2) as i64),
        false,
    );
    let director = ScoreDirector::with_descriptor(plan, (balance,), descriptor(), |p, index| {
        usize::from(index == 0) * p.routes.len()
    });
    let mut scope = SolverScope::new(director).with_seed(11);
    scope.inphase_step_count_limit = Some(12);
    let empty = std::iter::empty::<(String, String)>;
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "static lists".into(),
            CandidateTraceExecutionPolicy::known("test", empty()),
            CandidateTracePhasePlan::known("test", empty(), vec![]),
            None,
        ),
        1,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    runner.on_solver_terminal(&mut scope);
    let mut assigned = assigned_elements(scope.working_solution());
    assigned.sort_unstable();
    assert_eq!(assigned, scope.working_solution().elements);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(trace.choices.iter().all(|report| report.updates.is_empty()));
    if !phases.is_empty() {
        // A swap cannot improve balance. The second lane must commit the transfer.
        let explicit = &trace.choices[0];
        assert!(explicit.nodes[2][0].rejected > 0);
        assert_eq!(explicit.nodes[2][1].committed, 1);
    }
    trace.header.resolved_phase_plan
}

#[test]
fn static_list_construction_survives_omission_and_explicit_selectors_take_precedence() {
    for model in [static_model as fn(Scenario) -> Model, |scenario| {
        dynamic_model_with_profile(scenario, DynamicListProfile::Equivalent)
    }] {
        let automatic = run(model(Scenario::Cheapest), initial_plan(), "");
        let [construction, default_search] = automatic.children[0].children.as_slice() else {
            panic!("expected construction before default search")
        };
        assert_eq!(attribute(construction, "ran_child_phase"), "true");
        let step = construction
            .children
            .iter()
            .flat_map(|stage| &stage.children)
            .find(|step| attribute(step, "kind") == "list_cheapest_insertion")
            .unwrap();
        assert_eq!(attribute(step, "outcome"), "executed");
        assert_eq!(
            attribute(step, "reason"),
            "no_specialized_list_policy_declared"
        );

        let configured = run(
            model(Scenario::Cheapest),
            Plan {
                score: None,
                elements: (0..8).collect(),
                routes: vec![(0..8).collect(), vec![]],
            },
            r#"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 1
[phases.acceptor]
type = "hill_climbing"
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
selection_order = "round_robin"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
selection_order = "original"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 1
"#,
        );
        let explicit = &configured.children[0].children[0];
        let omitted = &configured.children[1].children[0];
        for search in [default_search, explicit, omitted] {
            assert_eq!(attribute(search, "search_policy"), "static");
            assert_eq!(attribute(search, "search_policy_reason"), "solver_request");
        }
        assert!(!default_search.children.is_empty());
        assert_eq!(omitted.children, default_search.children);
        assert!(explicit.children.is_empty());
        assert_eq!(attribute(explicit, "selector_count"), "2");
        assert_eq!(attribute(explicit, "selection_order"), "round_robin");
    }
}
