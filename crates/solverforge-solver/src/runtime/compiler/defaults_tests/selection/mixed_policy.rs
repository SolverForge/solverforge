use super::*;
use crate::__bench::CompiledRuntimeRunner;
use crate::phase::Phase;
use crate::scope::SolverScope;
use crate::stats::choice::WorkReport;
use crate::stats::{CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan};
use solverforge_config::{MoveThreadCount, SearchPolicy};
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

fn run(model: Model, policy: SearchPolicy) -> Vec<WorkReport> {
    let mut config = SolverConfig {
        random_seed: Some(11),
        search_policy: Some(policy),
        move_thread_count: MoveThreadCount::None,
        ..Default::default()
    };
    for weighting in ["candidate_count", "equal"] {
        let phase = SolverConfig::from_toml_str(&format!(
            r#"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 8
[phases.acceptor]
type = "hill_climbing"
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
weighting = "{weighting}"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
selection_order = "original"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
"#
        ))
        .unwrap();
        config.phases.extend(phase.phases);
    }
    let context = SearchContext::new(descriptor(), model, config.resolved_random_seed()).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut config, context).unwrap();
    let plan = Plan {
        score: None,
        elements: (0..32).collect(),
        routes: vec![(0..32).collect(), vec![]],
    };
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
    let empty = std::iter::empty::<(String, String)>;
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "mixed".into(),
            CandidateTraceExecutionPolicy::known("test", empty()),
            CandidateTracePhasePlan::known("test", empty(), vec![]),
            None,
        ),
        1,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    runner.on_solver_terminal(&mut scope);
    let routes = &scope.working_solution().routes;
    assert_eq!((routes[0].len(), routes[1].len()), (16, 16));
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert_eq!(trace.choices.len(), 2);
    for (index, eligibility) in ["root=candidate_count", "root=eligible"]
        .into_iter()
        .enumerate()
    {
        let phase = &trace.header.resolved_phase_plan.children[index].children[0];
        let attr = |key: &str| {
            phase
                .attributes
                .iter()
                .find(|a| a.key == key)
                .unwrap()
                .value
                .as_str()
        };
        let expected = match (policy, index) {
            (SearchPolicy::Adaptive, 0) => ("static", "incompatible_selector"),
            (SearchPolicy::Adaptive, _) => ("adaptive", "solver_request"),
            (SearchPolicy::Static, _) => ("static", "solver_request"),
        };
        assert_eq!(attr("selector_eligibility"), eligibility);
        assert_eq!(
            (attr("search_policy"), attr("search_policy_reason")),
            expected
        );
        assert_eq!(trace.choices[index].nodes[2][0].committed, 8);
        assert!(trace.choices[index].nodes[2][1].rejected > 0);
    }
    trace.choices
}

#[test]
fn candidate_count_keeps_static_turns_while_equal_weight_sibling_learns() {
    for model in [static_model as fn(Scenario) -> Model, |scenario| {
        dynamic_model_with_profile(scenario, DynamicListProfile::Equivalent)
    }] {
        let fixed = run(model(Scenario::Cheapest), SearchPolicy::Static);
        let mixed = run(model(Scenario::Cheapest), SearchPolicy::Adaptive);
        assert_eq!(mixed[0], fixed[0]);
        assert!(mixed[0].updates.is_empty());
        assert!(fixed[1].updates.is_empty());
        assert!(!mixed[1].updates.is_empty());
        assert_ne!(mixed[1].consumed, fixed[1].consumed);
    }
}
