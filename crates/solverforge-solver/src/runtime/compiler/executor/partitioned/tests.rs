//! Child policies read from the declarations compilation retained.

use super::*;
use crate::builder::{RuntimeModel, SearchContext, VariableSlot};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
use crate::heuristic::selector::scalar_neighborhood::tests::{descriptor, tracked_slot, Plan};
use crate::phase::partitioned::SolutionPartitioner;
use solverforge_config::SolverConfig;

#[derive(Debug)]
struct Whole;

impl SolutionPartitioner<Plan> for Whole {
    fn partition(&self, solution: &Plan) -> Vec<Plan> {
        vec![solution.clone()]
    }

    fn merge(&self, _: &Plan, mut partitions: Vec<Plan>) -> Plan {
        partitions.remove(0)
    }
}

fn retain<E>(
    config: &impl RuntimeConfig,
    input: &RuntimeGraphInput<Plan, usize, Meter, Meter, E>,
) -> Vec<PartitionPhases<Plan, usize, Meter, Meter>>
where
    E: RuntimeExtensionRegistry<Plan, usize, Meter, Meter>,
{
    let mut partitions = Vec::new();
    for (index, phase) in config.phases().iter().enumerate() {
        let PhaseConfig::PartitionedSearch(phase) = phase else {
            continue;
        };
        let child = partition_child_config(config, phase);
        let nested = retain(&&child, input);
        let graph = compile_subgraph(&child, input, &mut false)
            .unwrap_or_else(|error| panic!("child phases compile: {error}"));
        partitions.push(PartitionPhases::retain(index, graph, nested));
    }
    partitions
}

fn plan(toml: &str) -> CandidateTracePhasePlan {
    let config = SolverConfig::from_toml_str(toml).unwrap();
    let model = RuntimeModel::new(vec![VariableSlot::DynamicScalar(tracked_slot().0)]);
    let context: SearchContext<Plan> =
        SearchContext::new(descriptor(), model, config.resolved_random_seed()).unwrap();
    let (context, extensions) = context
        .defaults()
        .partitioner("whole", |_| Whole)
        .into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);
    partitioned_plan(&config, 0, &retain(&config, &input))
}

fn attribute<'a>(plan: &'a CandidateTracePhasePlan, key: &str) -> Option<&'a str> {
    plan.attributes
        .iter()
        .find(|attribute| attribute.key == key)
        .map(|attribute| attribute.value.as_str())
}

/// Every reported policy and its reason, in phase order.
fn policies(plan: &CandidateTracePhasePlan) -> Vec<(&str, &str)> {
    attribute(plan, "search_policy")
        .map(|policy| (policy, attribute(plan, "search_policy_reason").unwrap()))
        .into_iter()
        .chain(plan.children.iter().flat_map(policies))
        .collect()
}

const UNION: &str = r#"
[[phases.child_phases]]
type = "local_search"
[phases.child_phases.move_selector]
type = "union_move_selector"
[[phases.child_phases.move_selector.selectors]]
type = "change_move_selector"
[[phases.child_phases.move_selector.selectors]]
type = "swap_move_selector"
"#;

#[test]
fn partition_plan_reports_each_child_policy_and_stays_incomplete() {
    let opted_out = UNION.replace(
        "type = \"local_search\"",
        "type = \"local_search\"\nsearch_policy = \"static\"",
    );
    let plan = plan(&format!(
        r#"
random_seed = 11
search_policy = "adaptive"
[[phases]]
type = "partitioned_search"
partitioner = "whole"
[[phases.child_phases]]
type = "construction_heuristic"
construction_heuristic_type = "first_fit"
{UNION}{opted_out}
[[phases.child_phases]]
type = "local_search"
[phases.child_phases.move_selector]
type = "change_move_selector"
[[phases.child_phases]]
type = "partitioned_search"
partitioner = "whole"
[[phases.child_phases.child_phases]]
type = "local_search"
"#
    ));

    assert_eq!(
        policies(&plan),
        [
            ("adaptive", "solver_request"),
            ("static", "phase_request"),
            ("static", "incompatible_selector"),
            ("adaptive", "solver_request"),
        ]
    );
    assert_eq!(
        plan.kind,
        "solverforge.runtime.extension.partitioned_search"
    );
    assert!(plan.opaque && !plan.is_complete());
    for (index, child) in plan.children.iter().enumerate() {
        assert_eq!(
            attribute(child, "phase_index"),
            Some(index.to_string().as_str())
        );
        assert_eq!(attribute(child, "outcome"), None);
    }
    let search = &plan.children[1].children[0];
    assert_eq!(
        attribute(search, "selector_eligibility"),
        Some("root=eligible")
    );
    let nested = &plan.children[4].children[0];
    assert!(nested.opaque);
    assert_eq!(nested.children.len(), 1);
}

#[test]
fn partition_plan_separates_a_child_request_from_no_request() {
    let requested = UNION.replace(
        "type = \"local_search\"",
        "type = \"local_search\"\nsearch_policy = \"adaptive\"",
    );
    let plan = plan(&format!(
        "[[phases]]\ntype = \"partitioned_search\"\npartitioner = \"whole\"\n{UNION}{requested}"
    ));
    assert_eq!(
        policies(&plan),
        [("static", "not_qualified"), ("adaptive", "phase_request")]
    );
}

#[test]
fn omitted_child_phases_report_default_search_only_when_it_can_run() {
    let omitted = r#"
search_policy = "adaptive"
[[phases]]
type = "partitioned_search"
partitioner = "whole"
"#;
    let unbounded = plan(omitted);
    assert!(policies(&unbounded).is_empty());

    let bounded = plan(&format!(
        "{omitted}[phases.termination]\nstep_count_limit = 5\n"
    ));
    assert_eq!(policies(&bounded), [("adaptive", "solver_request")]);
    let [construction, _] = bounded.children[0].children.as_slice() else {
        panic!("default phases report construction and local search");
    };
    assert!(construction.opaque);
}
