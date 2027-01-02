use super::*;
use crate::phase::partitioned::SolutionPartitioner;
use solverforge_config::{LocalSearchConfig, PartitionedSearchConfig, PhaseConfig, SearchPolicy};

#[derive(Debug)]
struct Whole;

impl SolutionPartitioner<Plan> for Whole {
    fn partition(&self, _: &Plan) -> Vec<Plan> {
        unreachable!("compilation must not partition the solution")
    }

    fn merge(&self, _: &Plan, _: Vec<Plan>) -> Plan {
        unreachable!("compilation must not merge partitions")
    }
}

fn partition(child_phases: Vec<PhaseConfig>) -> PhaseConfig {
    PhaseConfig::PartitionedSearch(PartitionedSearchConfig {
        partitioner: Some("whole".into()),
        child_phases,
        ..Default::default()
    })
}

fn compile(phases: Vec<PhaseConfig>) -> Result<(), String> {
    let config = SolverConfig {
        search_policy: Some(SearchPolicy::Adaptive),
        phases,
        ..Default::default()
    };
    let context = SearchContext::new(
        descriptor(),
        static_model(Scenario::Cvrp),
        config.resolved_random_seed(),
    )
    .unwrap();
    let (context, extensions) = context
        .defaults()
        .partitioner("whole", |_| Whole)
        .into_runtime_parts();
    compile_runtime_graph(config, RuntimeGraphInput::new(context, extensions))
        .map(|_| ())
        .map_err(|error| {
            assert_eq!(error.path, "search_policy");
            error.to_string()
        })
}

#[test]
fn solver_adaptive_distinguishes_opt_out_from_incompatible_selectors_across_partitions() {
    let opted_out = || {
        PhaseConfig::LocalSearch(LocalSearchConfig {
            search_policy: Some(SearchPolicy::Static),
            ..Default::default()
        })
    };
    let unsupported = || {
        SolverConfig::from_toml_str(
            r#"
[[phases]]
type = "local_search"
[phases.move_selector]
type = "list_swap_move_selector"
"#,
        )
        .unwrap()
        .phases
        .remove(0)
    };
    let explicit = SolverConfig::from_toml_str(
        r#"
[[phases]]
type = "local_search"
search_policy = "static"
[phases.move_selector]
type = "union_move_selector"
selection_order = "stratified_random"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors]]
type = "list_swap_move_selector"
"#,
    )
    .unwrap();
    for phases in [
        explicit.phases,
        vec![opted_out()],
        vec![partition(vec![partition(vec![opted_out()])]), unsupported()],
    ] {
        let error = compile(phases).unwrap_err();
        assert!(error.contains("search_policy = \"static\""), "{error}");
        assert!(!error.contains("stratified_random"), "{error}");
    }
    let mut incompatible = unsupported();
    let PhaseConfig::LocalSearch(phase) = &mut incompatible else {
        unreachable!()
    };
    phase.search_policy = Some(SearchPolicy::Static);
    let error = compile(vec![incompatible]).unwrap_err();
    assert!(error.contains("stratified_random"), "{error}");
    let error = compile(vec![partition(vec![])]).unwrap_err();
    assert!(error.contains("[termination]"), "{error}");
    compile(vec![
        partition(vec![opted_out()]),
        partition(vec![PhaseConfig::LocalSearch(LocalSearchConfig::default())]),
    ])
    .unwrap();
}
