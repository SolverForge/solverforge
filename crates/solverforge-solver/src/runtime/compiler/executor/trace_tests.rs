use solverforge_config::ConstructionHeuristicType;

use super::execution_record::{
    DefaultConstructionStageExecutionRecord, DefaultRuntimeConstructionExecution,
    ResolvedConstructionExecutionOutcome, ResolvedConstructionExecutionStep,
};
use super::trace::default_construction_plan;
use crate::runtime::compiler::{
    DefaultConstructionReason, DefaultConstructionStage, DefaultConstructionStepKind,
    DefaultPreconstructionStage,
};

fn executed_stage(
    stage: DefaultConstructionStage,
    kind: DefaultConstructionStepKind,
    reason: DefaultConstructionReason,
) -> DefaultConstructionStageExecutionRecord {
    DefaultConstructionStageExecutionRecord {
        stage,
        outcome: ResolvedConstructionExecutionOutcome::Executed,
        steps: vec![ResolvedConstructionExecutionStep {
            kind,
            reason,
            required_only: false,
            rank_support: false,
            target: None,
            list_policies: None,
            time_budget_ms: None,
            outcome: ResolvedConstructionExecutionOutcome::Executed,
        }],
    }
}

#[test]
fn default_terminal_trace_keeps_clarke_wright_then_k_opt_exactly() {
    let execution = DefaultRuntimeConstructionExecution {
        ran_child_phase: true,
        stages: vec![
            executed_stage(
                DefaultConstructionStage::Preconstruction(
                    DefaultPreconstructionStage::ListConstruction,
                ),
                DefaultConstructionStepKind::ListConstruction(
                    ConstructionHeuristicType::ListClarkeWright,
                ),
                DefaultConstructionReason::SavingsDeclared,
            ),
            executed_stage(
                DefaultConstructionStage::PostConstructionKOpt,
                DefaultConstructionStepKind::ListKOpt,
                DefaultConstructionReason::RouteWithContent,
            ),
        ],
    };

    let plan = default_construction_plan(&execution, &solverforge_config::SolverConfig::default());
    let executed_kinds = plan
        .children
        .iter()
        .flat_map(|stage| stage.children.iter())
        .map(|step| step.kind.as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        executed_kinds,
        [
            "solverforge.runtime.construction.clarke_wright",
            "solverforge.runtime.construction.k_opt",
        ]
    );
    let reasons = plan
        .children
        .iter()
        .flat_map(|stage| stage.children.iter())
        .map(|step| {
            step.attributes
                .iter()
                .find(|attribute| attribute.key == "reason")
                .map(|attribute| attribute.value.as_str())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [
            Some("savings_hooks_declared"),
            Some("route_hooks_declared_and_route_non_empty"),
        ]
    );
    assert!(
        plan.is_complete(),
        "terminal construction trace must not be opaque"
    );
}

#[test]
fn default_trace_reports_the_optional_pass_time_budget() {
    let mut stage = executed_stage(
        DefaultConstructionStage::Preconstruction(DefaultPreconstructionStage::AssignmentOptional),
        DefaultConstructionStepKind::AssignmentOptional,
        DefaultConstructionReason::OnlyOptionalAssignmentsRemain,
    );
    stage.steps[0].time_budget_ms = Some(2000);
    let execution = DefaultRuntimeConstructionExecution {
        ran_child_phase: true,
        stages: vec![stage],
    };

    let plan = default_construction_plan(&execution, &solverforge_config::SolverConfig::default());
    let budget = plan
        .children
        .iter()
        .flat_map(|stage| stage.children.iter())
        .filter_map(|step| {
            step.attributes
                .iter()
                .find(|attribute| attribute.key == "time_budget_ms")
                .map(|attribute| attribute.value.as_str())
        })
        .collect::<Vec<_>>();
    assert_eq!(budget, ["2000"]);
}

#[test]
fn construction_ordering_distinguishes_phase_only_unsupported_and_skipped_work() {
    use solverforge_config::{LocalSearchConfig, PhaseConfig, SearchPolicy, SolverConfig};
    let mut solver = SolverConfig {
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            search_policy: Some(SearchPolicy::Adaptive),
            ..Default::default()
        })],
        ..Default::default()
    };
    let mut execution = DefaultRuntimeConstructionExecution {
        ran_child_phase: true,
        stages: vec![
            executed_stage(
                DefaultConstructionStage::Preconstruction(
                    DefaultPreconstructionStage::AssignmentOptional,
                ),
                DefaultConstructionStepKind::AssignmentOptional,
                DefaultConstructionReason::OnlyOptionalAssignmentsRemain,
            ),
            executed_stage(
                DefaultConstructionStage::PostConstructionKOpt,
                DefaultConstructionStepKind::ListKOpt,
                DefaultConstructionReason::RouteWithContent,
            ),
        ],
    };
    let check = |execution: &DefaultRuntimeConstructionExecution,
                 solver: &SolverConfig,
                 expected: [(&str, &str); 2]| {
        let plan = default_construction_plan(execution, solver);
        for (stage, (order, reason)) in plan.children.iter().zip(expected) {
            let attr = |key: &str| {
                stage.children[0]
                    .attributes
                    .iter()
                    .find(|a| a.key == key)
                    .unwrap()
                    .value
                    .as_str()
            };
            assert_eq!(attr("construction_ordering"), order);
            assert_eq!(attr("construction_ordering_reason"), reason);
        }
    };
    check(&execution, &solver, [("static", "phase_only"); 2]);
    solver.search_policy = Some(SearchPolicy::Adaptive);
    check(
        &execution,
        &solver,
        [
            ("static", "optional_assignment"),
            ("static", "unsupported_construction"),
        ],
    );
    execution.stages[0].steps[0].outcome = ResolvedConstructionExecutionOutcome::SkippedTerminated;
    check(
        &execution,
        &solver,
        [
            ("not_run", "skipped_terminated"),
            ("static", "unsupported_construction"),
        ],
    );
}
