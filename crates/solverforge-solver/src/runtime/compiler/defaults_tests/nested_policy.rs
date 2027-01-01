use super::*;
use crate::__bench::CompiledRuntimeRunner;
use crate::phase::Phase;
use crate::scope::SolverScope;
use crate::stats::choice::WorkReport;
use crate::stats::{CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan};
use solverforge_config::{MoveThreadCount, PhaseConfig, SearchPolicy};
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

fn run(model: Model, policy: Option<SearchPolicy>) -> WorkReport {
    let mut config = SolverConfig::from_toml_str(
        r#"
random_seed = 11
search_policy = "static"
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
selection_order = "round_robin"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors]]
type = "union_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "list_change_move_selector"
selection_order = "original"
[[phases.move_selector.selectors.selectors]]
type = "list_swap_move_selector"
"#,
    )
    .unwrap();
    config.move_thread_count = MoveThreadCount::None;
    let PhaseConfig::LocalSearch(phase) = &mut config.phases[0] else {
        unreachable!()
    };
    phase.search_policy = policy;
    let context = SearchContext::new(descriptor(), model, config.resolved_random_seed()).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut config, context).unwrap();
    let plan = Plan {
        score: None,
        elements: (0..32).collect(),
        routes: vec![(0..32).collect(), vec![]],
    };
    // Swaps preserve route lengths. Only a transfer to the shorter route can win.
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
            "nested".into(),
            CandidateTraceExecutionPolicy::known("test", empty()),
            CandidateTracePhasePlan::known("test", empty(), vec![]),
            None,
        ),
        1,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(
        scope.working_solution().routes,
        [(8..32).collect::<Vec<_>>(), (0..8).rev().collect()]
    );
    let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
    trace.choices.remove(0)
}

#[test]
fn phase_override_redirects_only_the_nested_union_under_round_robin() {
    // Postorder: outer swap, change, inner swap, inner union, outer union.
    const INNER: usize = 3;
    const OUTER: usize = 4;
    for model in [static_model as fn(Scenario) -> Model, |scenario| {
        dynamic_model_with_profile(scenario, DynamicListProfile::Equivalent)
    }] {
        let inherited = run(model(Scenario::Cheapest), None);
        let adaptive = run(model(Scenario::Cheapest), Some(SearchPolicy::Adaptive));
        assert!(inherited.updates.is_empty() && inherited.redirects.is_empty());
        for report in [&inherited, &adaptive] {
            assert!(report.shares[OUTER].iter().all(Option::is_none));
            let outer = report.consumed.iter().filter(|turn| turn.0 == OUTER);
            for (index, &(_, lane, attempts, yielded, _)) in outer.enumerate() {
                assert_eq!((lane, attempts, yielded), (index % 2, 1, true));
            }
            assert_eq!(report.nodes[OUTER][1].committed, 8);
            assert_eq!(report.nodes[INNER][0].incumbent_gains, 8);
            assert!(report.nodes[INNER][1].rejected > 0);
        }
        assert!(!adaptive.updates.is_empty());
        assert!(adaptive.updates.iter().all(|(node, _)| *node == INNER));
        let (&(node, lane), event) = adaptive.redirects.first_key_value().unwrap();
        assert_eq!(node, INNER);
        assert_ne!(lane, event.previous_lane);
        assert!(event.attempt > event.updated_after && event.updated_after > 0);
        let inner = |report: &WorkReport| {
            report
                .consumed
                .iter()
                .filter_map(|turn| (turn.0 == INNER).then_some(turn.1))
                .collect::<Vec<_>>()
        };
        let learned = inner(&adaptive);
        assert_eq!(learned[event.attempt as usize - 1], lane);
        assert_ne!(learned, inner(&inherited));
    }
}
