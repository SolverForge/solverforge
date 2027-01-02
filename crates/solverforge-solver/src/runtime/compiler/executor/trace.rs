//! Exact candidate-trace plans for frozen compiled runtime execution.
//!
//! These functions consume compiled declarations and executor records only.
//! They never inspect a live model, rebuild a selector, or turn an extension
//! into a made-up candidate source.

use solverforge_config::{ConstructionHeuristicConfig, LocalSearchConfig, SearchPolicy};
use solverforge_core::domain::PlanningSolution;

use crate::runtime::compiler::default_local_search::{
    selection_order_label, slot_signature, DefaultLocalSearchPlan,
};
use crate::runtime::compiler::graph::Eligibility;
use crate::runtime::compiler::{
    DefaultConstructionStage, DefaultConstructionStepKind, DefaultLocalSearchComponents,
    RuntimeConfig,
};
use crate::stats::CandidateTracePhasePlan;
use crate::CandidateTracePhaseAttribute;

use super::execution_record::ConstructionRequest;
use super::{
    DefaultConstructionStageExecutionRecord, DefaultRuntimeConstructionExecution,
    PreparedConstruction, ResolvedConstructionExecutionStep,
};

pub(super) fn prepared_construction_plan<
    S,
    V,
    DM,
    IDM,
    K: std::borrow::Borrow<ConstructionHeuristicConfig>,
>(
    construction: &PreparedConstruction<S, V, DM, IDM, K>,
    solver: &impl RuntimeConfig,
) -> CandidateTracePhasePlan
where
    S: PlanningSolution,
{
    let (kind, config, target_count) = match construction {
        PreparedConstruction::ScalarOrMixed {
            config, slot_order, ..
        } => (
            "solverforge.runtime.construction.scalar_or_mixed",
            config,
            slot_order.len(),
        ),
        PreparedConstruction::RoundRobin { config, slots } => (
            "solverforge.runtime.construction.round_robin",
            config,
            slots.len(),
        ),
        PreparedConstruction::CheapestInsertion { config, slots } => (
            "solverforge.runtime.construction.cheapest_insertion",
            config,
            slots.len(),
        ),
        PreparedConstruction::RegretInsertion { config, slots } => (
            "solverforge.runtime.construction.regret_insertion",
            config,
            slots.len(),
        ),
        PreparedConstruction::ClarkeWright { config, slots } => (
            // This canonical name deliberately identifies the savings path;
            // it must never collapse into generic/cheapest insertion trace.
            "solverforge.runtime.construction.clarke_wright",
            config,
            slots.len(),
        ),
        PreparedConstruction::KOpt { config, slots } => (
            "solverforge.runtime.construction.k_opt",
            config,
            slots.len(),
        ),
        PreparedConstruction::GroupedScalar { config, .. } => {
            ("solverforge.runtime.construction.grouped_scalar", config, 1)
        }
    };
    let (ordering, reason) = ConstructionRequest::from_config(solver).ordering(None);
    CandidateTracePhasePlan::known(
        kind,
        [
            ("config", construction_config_signature(config.borrow())),
            ("construction_ordering", ordering.into()),
            ("construction_ordering_reason", reason.into()),
            ("target_count", target_count.to_string()),
        ],
        Vec::new(),
    )
}

pub(super) fn default_construction_plan(
    execution: &DefaultRuntimeConstructionExecution,
    solver: &impl RuntimeConfig,
) -> CandidateTracePhasePlan {
    let request = ConstructionRequest::from_config(solver);
    CandidateTracePhasePlan::known(
        "solverforge.runtime.default_construction",
        [("ran_child_phase", execution.ran_child_phase.to_string())],
        execution
            .stages
            .iter()
            .map(|stage| default_stage_plan(stage, request))
            .collect(),
    )
}

pub(super) fn phase_with_outcome(
    phase_index: usize,
    outcome: &str,
    child: CandidateTracePhasePlan,
) -> CandidateTracePhasePlan {
    CandidateTracePhasePlan::known(
        "solverforge.runtime.phase",
        [
            ("outcome", outcome.to_string()),
            ("phase_index", phase_index.to_string()),
        ],
        vec![child],
    )
}

/// Trace the resolved policy without mutating the shared declaration.
pub(super) fn local_search_config_plan(
    config: &LocalSearchConfig,
    resolved: Option<solverforge_config::SearchPolicy>,
    components: DefaultLocalSearchComponents,
    omitted: Option<&DefaultLocalSearchPlan>,
) -> CandidateTracePhasePlan {
    use solverforge_config::{LocalSearchType, MoveSelectorConfig, UnionWeighting};
    if config.local_search_type == LocalSearchType::VariableNeighborhoodDescent {
        return CandidateTracePhasePlan::known(
            "solverforge.runtime.local_search.variable_neighborhood_descent",
            [
                ("config", format!("{config:?}")),
                ("selector_count", config.neighborhoods.len().to_string()),
            ],
            Vec::new(),
        );
    }
    let mut attributes = local_search_attributes(config, resolved, components);
    let children = if let Some(plan) = omitted {
        attributes.extend(plan.selector_attributes());
        plan.candidate_trace_selector_children()
    } else {
        match &config.move_selector {
            Some(MoveSelectorConfig::UnionMoveSelector(union)) => {
                let weighting = match union.weighting.unwrap_or_default() {
                    UnionWeighting::Equal => "equal".to_string(),
                    UnionWeighting::Fixed => format!("fixed:{:?}", union.weights),
                    UnionWeighting::CandidateCount => "candidate_count".to_string(),
                };
                attributes.extend([
                    ("selector_count", union.selectors.len().to_string()),
                    (
                        "selection_order",
                        selection_order_label(union.selection_order.unwrap_or_default())
                            .to_string(),
                    ),
                    ("weighting", weighting),
                ]);
            }
            _ => attributes.push(("selector_count", "1".to_string())),
        }
        Vec::new()
    };
    CandidateTracePhasePlan::known(
        "solverforge.runtime.local_search.acceptor_forager",
        attributes,
        children,
    )
}

pub(super) fn extension_plan(kind: &str) -> CandidateTracePhasePlan {
    // Extensions have no candidate-trace contract. Preserve that fact rather
    // than fabricating an equivalent selector/phase plan.
    CandidateTracePhasePlan::opaque(format!("solverforge.runtime.extension.{kind}"))
}

/// The partitioner decides the split and the merge, so the node stays opaque
/// and the plan incomplete even though its child declarations are known.
pub(super) fn partitioned_extension_plan(
    children: Vec<CandidateTracePhasePlan>,
) -> CandidateTracePhasePlan {
    CandidateTracePhasePlan {
        children,
        ..extension_plan("partitioned_search")
    }
}

/// Adds `key` to a plan node, keeping its attributes sorted and unique.
pub(super) fn insert_attribute(plan: &mut CandidateTracePhasePlan, key: &str, value: String) {
    let position = plan
        .attributes
        .binary_search_by(|attribute| attribute.key.as_str().cmp(key))
        .expect_err("a resolved attribute is added once");
    plan.attributes.insert(
        position,
        CandidateTracePhaseAttribute {
            key: key.to_string(),
            value,
        },
    );
}

pub(super) fn add_eligibility(plan: &mut CandidateTracePhasePlan, facts: &Eligibility) {
    let report = facts.report();
    if !report.is_empty() {
        insert_attribute(plan, "selector_eligibility", report);
    }
}

/// Keep the resolved choice distinct from its source: a solver-wide request
/// can skip an incompatible phase while still adapting a later one.
pub(super) fn policy_plan(
    mut plan: CandidateTracePhasePlan,
    solver: &impl RuntimeConfig,
    requested: Option<SearchPolicy>,
    resolved: Option<SearchPolicy>,
) -> CandidateTracePhasePlan {
    let active = resolved == Some(SearchPolicy::Adaptive);
    let reason = match (requested, solver.root().search_policy) {
        (Some(_), _) => "phase_request",
        (None, Some(SearchPolicy::Adaptive)) if !active => "incompatible_selector",
        (None, Some(_)) => "solver_request",
        (None, None) => "not_qualified",
    };
    insert_attribute(
        &mut plan,
        "search_policy",
        if active { "adaptive" } else { "static" }.into(),
    );
    insert_attribute(&mut plan, "search_policy_reason", reason.into());
    plan
}

fn default_stage_plan(
    record: &DefaultConstructionStageExecutionRecord,
    request: ConstructionRequest,
) -> CandidateTracePhasePlan {
    CandidateTracePhasePlan::known(
        "solverforge.runtime.default_construction.stage",
        [
            ("outcome", record.outcome.as_str().to_string()),
            ("stage", default_stage_label(record.stage).to_string()),
        ],
        record
            .steps
            .iter()
            .map(|step| default_step_plan(step, request))
            .collect(),
    )
}

fn default_step_plan(
    step: &ResolvedConstructionExecutionStep,
    request: ConstructionRequest,
) -> CandidateTracePhasePlan {
    let (ordering, reason) = request.ordering(Some(step));
    let mut attributes = vec![
        ("construction_ordering".to_string(), ordering.to_string()),
        (
            "construction_ordering_reason".to_string(),
            reason.to_string(),
        ),
        (
            "kind".to_string(),
            default_step_kind_label(step.kind).to_string(),
        ),
        ("outcome".to_string(), step.outcome.as_str().to_string()),
        ("reason".to_string(), step.reason.trace_label().to_string()),
        ("required_only".to_string(), step.required_only.to_string()),
        (
            "target".to_string(),
            step.target
                .as_ref()
                .map_or_else(|| "none".to_string(), slot_signature),
        ),
    ];
    if let Some(milliseconds) = step.time_budget_ms {
        attributes.push(("time_budget_ms".to_string(), milliseconds.to_string()));
    }
    if let Some(policies) = &step.list_policies {
        match step.kind {
            DefaultConstructionStepKind::ListConstruction(
                solverforge_config::ConstructionHeuristicType::ListClarkeWright,
            ) => attributes.extend([
                ("ownership".to_string(), policies.ownership.to_string()),
                (
                    "route_feasibility".to_string(),
                    policies.route_feasibility.to_string(),
                ),
                ("route_read".to_string(), policies.route_read.to_string()),
                (
                    "route_replace".to_string(),
                    policies.route_replace.to_string(),
                ),
                (
                    "savings_metric_class".to_string(),
                    policies.savings_metric_class.to_string(),
                ),
            ]),
            DefaultConstructionStepKind::ListConstruction(_)
            | DefaultConstructionStepKind::ListCompletion => attributes.extend([
                (
                    "construction_order".to_string(),
                    policies.construction_order.to_string(),
                ),
                ("ownership".to_string(), policies.ownership.to_string()),
                ("precedence".to_string(), policies.precedence.to_string()),
            ]),
            DefaultConstructionStepKind::ListKOpt => attributes.extend([
                (
                    "route_feasibility".to_string(),
                    policies.route_feasibility.to_string(),
                ),
                ("route_read".to_string(), policies.route_read.to_string()),
                (
                    "route_replace".to_string(),
                    policies.route_replace.to_string(),
                ),
            ]),
            DefaultConstructionStepKind::AssignmentRequired
            | DefaultConstructionStepKind::AssignmentOptional
            | DefaultConstructionStepKind::ScalarFirstFit => {}
        }
    }
    CandidateTracePhasePlan::known(
        default_step_kind_trace_name(step.kind),
        attributes,
        Vec::new(),
    )
}

fn local_search_attributes(
    config: &LocalSearchConfig,
    resolved: Option<solverforge_config::SearchPolicy>,
    components: DefaultLocalSearchComponents,
) -> Vec<(&'static str, String)> {
    let solverforge_config::LocalSearchConfig {
        search_policy: _,
        local_search_type,
        acceptor,
        forager,
        score_tie_break,
        move_selector,
        neighborhoods,
        termination,
    } = config;
    let signature = format!(
        "LocalSearchConfig {{ search_policy: {resolved:?}, local_search_type: {local_search_type:?}, \
         acceptor: {acceptor:?}, forager: {forager:?}, score_tie_break: {score_tie_break:?}, \
         move_selector: {move_selector:?}, neighborhoods: {neighborhoods:?}, termination: {termination:?} }}"
    );
    vec![
        ("config", signature),
        (
            "acceptor",
            config.acceptor.as_ref().map_or_else(
                || format!("default:{:?}", components.acceptor),
                |acceptor| format!("configured:{acceptor:?}"),
            ),
        ),
        (
            "forager",
            config.forager.as_ref().map_or_else(
                || {
                    if config.acceptor.as_ref().is_some_and(|acceptor| {
                        matches!(acceptor, solverforge_config::AcceptorConfig::TabuSearch(_))
                    }) {
                        "implicit_tabu:BestScore".to_string()
                    } else {
                        format!("default:{:?}", components.forager)
                    }
                },
                |forager| format!("configured:{forager:?}"),
            ),
        ),
    ]
}

/// The accepted-count horizon an acceptor/forager phase runs with: an
/// omitted forager takes the default policy's, an explicit `accepted_count`
/// with no `limit` takes 1, and foragers without an accepted-count horizon
/// report `none`.
///
/// Resolved from the lowered phase when the solve publishes its plan, not
/// at compile time: compiling a runner allocates nothing for diagnostics.
pub(super) fn effective_accepted_count_limit(
    tabu_acceptor: bool,
    forager: Option<&solverforge_config::ForagerConfig>,
    components: DefaultLocalSearchComponents,
) -> String {
    use crate::runtime::compiler::DefaultLocalSearchForagerPolicy;
    use solverforge_config::ForagerConfig;

    let limit = match forager {
        Some(ForagerConfig::AcceptedCount(accepted)) => Some(accepted.limit.unwrap_or(1)),
        Some(_) => None,
        None if tabu_acceptor => None,
        None => match components.forager {
            DefaultLocalSearchForagerPolicy::AcceptedCount { limit } => Some(limit),
            DefaultLocalSearchForagerPolicy::FirstLastStepScoreImproving {
                accepted_count_limit,
            } => accepted_count_limit,
        },
    };
    limit.map_or_else(|| "none".to_string(), |limit| limit.to_string())
}

fn construction_config_signature(config: &ConstructionHeuristicConfig) -> String {
    format!("{config:?}")
}

fn default_stage_label(stage: DefaultConstructionStage) -> &'static str {
    match stage {
        DefaultConstructionStage::Preconstruction(
            crate::runtime::compiler::DefaultPreconstructionStage::ListConstruction,
        ) => "list_construction",
        DefaultConstructionStage::Preconstruction(
            crate::runtime::compiler::DefaultPreconstructionStage::ListCompletion,
        ) => "list_completion",
        DefaultConstructionStage::Preconstruction(
            crate::runtime::compiler::DefaultPreconstructionStage::AssignmentRequired,
        ) => "assignment_required",
        DefaultConstructionStage::Preconstruction(
            crate::runtime::compiler::DefaultPreconstructionStage::AssignmentOptional,
        ) => "assignment_optional",
        DefaultConstructionStage::Preconstruction(
            crate::runtime::compiler::DefaultPreconstructionStage::ScalarFirstFit,
        ) => "scalar_first_fit",
        DefaultConstructionStage::PostConstructionKOpt => "postconstruction_k_opt",
    }
}

fn default_step_kind_label(kind: DefaultConstructionStepKind) -> &'static str {
    match kind {
        DefaultConstructionStepKind::ListConstruction(heuristic) => match heuristic {
            solverforge_config::ConstructionHeuristicType::ListRoundRobin => "list_round_robin",
            solverforge_config::ConstructionHeuristicType::ListCheapestInsertion => {
                "list_cheapest_insertion"
            }
            solverforge_config::ConstructionHeuristicType::ListRegretInsertion => {
                "list_regret_insertion"
            }
            solverforge_config::ConstructionHeuristicType::ListClarkeWright => "list_clarke_wright",
            other => panic!("default list construction retained invalid heuristic {other:?}"),
        },
        DefaultConstructionStepKind::ListCompletion => "list_completion_cheapest_insertion",
        DefaultConstructionStepKind::AssignmentRequired => "assignment_required",
        DefaultConstructionStepKind::AssignmentOptional => "assignment_optional",
        DefaultConstructionStepKind::ScalarFirstFit => "scalar_first_fit",
        DefaultConstructionStepKind::ListKOpt => "list_k_opt",
    }
}

fn default_step_kind_trace_name(kind: DefaultConstructionStepKind) -> &'static str {
    match kind {
        DefaultConstructionStepKind::ListConstruction(
            solverforge_config::ConstructionHeuristicType::ListClarkeWright,
        ) => "solverforge.runtime.construction.clarke_wright",
        DefaultConstructionStepKind::ListConstruction(
            solverforge_config::ConstructionHeuristicType::ListRoundRobin,
        ) => "solverforge.runtime.construction.round_robin",
        DefaultConstructionStepKind::ListConstruction(
            solverforge_config::ConstructionHeuristicType::ListCheapestInsertion,
        ) => "solverforge.runtime.construction.cheapest_insertion",
        DefaultConstructionStepKind::ListConstruction(
            solverforge_config::ConstructionHeuristicType::ListRegretInsertion,
        ) => "solverforge.runtime.construction.regret_insertion",
        DefaultConstructionStepKind::ListCompletion => {
            "solverforge.runtime.construction.cheapest_insertion"
        }
        DefaultConstructionStepKind::AssignmentRequired
        | DefaultConstructionStepKind::AssignmentOptional => {
            "solverforge.runtime.construction.grouped_scalar"
        }
        DefaultConstructionStepKind::ScalarFirstFit => {
            "solverforge.runtime.construction.scalar_or_mixed"
        }
        DefaultConstructionStepKind::ListKOpt => "solverforge.runtime.construction.k_opt",
        DefaultConstructionStepKind::ListConstruction(other) => {
            panic!("default list construction retained invalid heuristic {other:?}")
        }
    }
}
