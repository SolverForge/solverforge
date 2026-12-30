use crate::heuristic::selector::decorator::vec_union::FixedWeights;
use crate::heuristic::selector::scalar_neighborhood::ScalarNeighborhoodKind;
use solverforge_config::{MoveSelectorConfig, SelectionOrder};
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};

use crate::builder::{CandidateMetricId, RuntimeModel, RuntimeProviderHandle};

use super::graph::{
    rebase_graph, CompiledProviderPlan, CompiledSelectorGraph, CompiledSelectorNode,
    CompiledSelectorNodeId, ListLeafKind, ProviderBindingPlan, ProviderBindingPolicy,
    ProviderMoveKind, ProviderPullTiming, ProviderSchedule, SelectorGraphBuilder,
    GROUP_PROVIDER_ROTATION_SALT, PYTHON_PROVIDER_CANDIDATE_CONTRACT,
    STATIC_GROUP_PROVIDER_ROTATION_SALT,
};
use super::providers::{
    compile_conflict_repair, scalar_group_provider_slots, unscoped_dynamic_provider_slots,
};
use super::slots::{compile_list_leaf, compile_scalar_leaf, ListTarget};
use super::types::{RuntimeCompileError, RuntimeCompileErrorKind};

mod grouped;
use grouped::{compile_candidate_metric, compile_grouped_or_provider_selector};

/// Only repair leaves need to retain a route back to their declaration.
pub(super) enum SelectorOrigin<'a> {
    Move,
    Neighborhood(usize),
    Default(
        usize,
        &'a super::default_local_search::DefaultLocalSearchSelectorDeclaration,
    ),
    Child(&'a Self, usize),
}

impl SelectorOrigin<'_> {
    fn repair(&self) -> super::providers::RepairSelector {
        use super::providers::RepairSelector;
        let mut children = Vec::new();
        let mut origin = self;
        let neighborhood = loop {
            match origin {
                Self::Default(index, _) => return RepairSelector::Default(*index),
                Self::Move => break None,
                Self::Neighborhood(index) => break Some(*index),
                Self::Child(parent, index) => {
                    children.push(*index);
                    origin = parent;
                }
            }
        };
        children.reverse();
        RepairSelector::Configured {
            neighborhood,
            children,
        }
    }
}

pub(super) fn compile_selector<S, V, DM, IDM>(
    config: &MoveSelectorConfig,
    default_candidate_order: SelectionOrder,
    path: &str,
    descriptor: &SolutionDescriptor,
    model: &RuntimeModel<S, V, DM, IDM>,
) -> Result<CompiledSelectorGraph<S, V, DM, IDM>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    V: Clone,
    DM: Clone,
    IDM: Clone,
{
    compile_selector_with_slots(
        config,
        default_candidate_order,
        path,
        descriptor,
        model,
        SelectorOrigin::Move,
    )
}

pub(super) fn compile_selector_with_slots<S, V, DM, IDM>(
    config: &MoveSelectorConfig,
    default_candidate_order: SelectionOrder,
    path: &str,
    descriptor: &SolutionDescriptor,
    model: &RuntimeModel<S, V, DM, IDM>,
    origin: SelectorOrigin<'_>,
) -> Result<CompiledSelectorGraph<S, V, DM, IDM>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    V: Clone,
    DM: Clone,
    IDM: Clone,
{
    let candidate_order = config.selection_order().unwrap_or(default_candidate_order);
    let candidate_metric = compile_candidate_metric(config, candidate_order, path, model)?;
    let mut builder = SelectorGraphBuilder::default();
    let default = match origin {
        SelectorOrigin::Default(_, declaration) => Some(declaration),
        _ => None,
    };
    let scalar_target = |target| match default {
        Some(declaration) => super::slots::ScalarTarget::Exact(
            declaration.scalar.expect("default scalar declaration"),
        ),
        None => super::slots::ScalarTarget::Configured(target),
    };
    let list_leaf = |kind, candidate_metric, target: &solverforge_config::VariableTargetConfig| {
        let target = match default.map(|d| d.slots.as_slice()) {
            Some([id]) => ListTarget::Exact(id),
            Some(_) => unreachable!("each default list declaration selects exactly one slot"),
            None => ListTarget::Configured(target),
        };
        compile_list_leaf(
            kind,
            config,
            candidate_order,
            candidate_metric,
            target,
            path,
            descriptor,
            model,
        )
    };
    let root = match config {
        MoveSelectorConfig::ChangeMoveSelector(selector) => builder.push(compile_scalar_leaf(
            ScalarNeighborhoodKind::Change,
            config,
            candidate_order,
            candidate_metric,
            scalar_target(&selector.target),
            path,
            model,
        )?),
        MoveSelectorConfig::SwapMoveSelector(selector) => builder.push(compile_scalar_leaf(
            ScalarNeighborhoodKind::Swap,
            config,
            candidate_order,
            candidate_metric,
            scalar_target(&selector.target),
            path,
            model,
        )?),
        MoveSelectorConfig::NearbyChangeMoveSelector(selector) => {
            builder.push(compile_scalar_leaf(
                ScalarNeighborhoodKind::NearbyChange,
                config,
                candidate_order,
                candidate_metric,
                scalar_target(&selector.target),
                path,
                model,
            )?)
        }
        MoveSelectorConfig::NearbySwapMoveSelector(selector) => builder.push(compile_scalar_leaf(
            ScalarNeighborhoodKind::NearbySwap,
            config,
            candidate_order,
            candidate_metric,
            scalar_target(&selector.target),
            path,
            model,
        )?),
        MoveSelectorConfig::PillarChangeMoveSelector(selector) => {
            builder.push(compile_scalar_leaf(
                ScalarNeighborhoodKind::PillarChange,
                config,
                candidate_order,
                candidate_metric,
                scalar_target(&selector.target),
                path,
                model,
            )?)
        }
        MoveSelectorConfig::PillarSwapMoveSelector(selector) => builder.push(compile_scalar_leaf(
            ScalarNeighborhoodKind::PillarSwap,
            config,
            candidate_order,
            candidate_metric,
            scalar_target(&selector.target),
            path,
            model,
        )?),
        MoveSelectorConfig::RuinRecreateMoveSelector(selector) => {
            builder.push(compile_scalar_leaf(
                ScalarNeighborhoodKind::RuinRecreate,
                config,
                candidate_order,
                candidate_metric,
                scalar_target(&selector.target),
                path,
                model,
            )?)
        }
        MoveSelectorConfig::ListChangeMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::Change,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::NearbyListChangeMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::NearbyChange,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::ListSwapMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::Swap,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::ListPermuteMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::Permute,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::ListPrecedenceMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::Precedence,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::NearbyListSwapMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::NearbySwap,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::SublistChangeMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::SublistChange,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::SublistSwapMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::SublistSwap,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::ListReverseMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::Reverse,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::KOptMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::KOpt,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::ListRuinMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::Ruin,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::ListGroupChangeMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::GroupChange,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::ListGroupSwapMoveSelector(selector) => builder.push(list_leaf(
            ListLeafKind::GroupSwap,
            candidate_metric,
            &selector.target,
        )?),
        MoveSelectorConfig::GroupedScalarMoveSelector(grouped) => {
            compile_grouped_or_provider_selector(
                grouped,
                candidate_order,
                candidate_metric,
                path,
                model,
                &mut builder,
            )?
        }
        MoveSelectorConfig::ConflictRepairMoveSelector(_)
        | MoveSelectorConfig::CompoundConflictRepairMoveSelector(_) => {
            builder.push(compile_conflict_repair(
                config,
                origin.repair(),
                candidate_order,
                candidate_metric,
                path,
                model,
            )?)
        }
        MoveSelectorConfig::LimitedNeighborhood(limit) => {
            let selector = compile_selector_with_slots(
                limit.selector.as_ref(),
                default_candidate_order,
                &format!("{path}.selector"),
                descriptor,
                model,
                SelectorOrigin::Child(&origin, 0),
            )?;
            let selector_root = rebase_graph(&mut builder, selector);
            builder.push(CompiledSelectorNode::Limited {
                selected_count_limit: limit.selected_count_limit,
                selector: selector_root,
            })
        }
        MoveSelectorConfig::UnionMoveSelector(union) => {
            if union.selectors.is_empty() {
                return Err(RuntimeCompileError {
                    path: path.to_string(),
                    kind: RuntimeCompileErrorKind::EmptyUnion,
                });
            }
            let children = union
                .selectors
                .iter()
                .enumerate()
                .map(|(index, child)| {
                    compile_selector_with_slots(
                        child,
                        default_candidate_order,
                        &format!("{path}.selectors[{index}]"),
                        descriptor,
                        model,
                        SelectorOrigin::Child(&origin, index),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            let weighting_error = match union.weighting.unwrap_or_default() {
                solverforge_config::UnionWeighting::Equal if !union.weights.is_empty() => {
                    Some("equal union weighting does not accept explicit weights")
                }
                solverforge_config::UnionWeighting::Fixed
                    if union.weights.len() != children.len() =>
                {
                    Some("fixed union weight count must match selector count")
                }
                solverforge_config::UnionWeighting::Fixed
                    if union.weights.iter().all(|weight| *weight == 0) =>
                {
                    Some("fixed union weights need at least one positive weight; zero disables a child")
                }
                solverforge_config::UnionWeighting::CandidateCount if !union.weights.is_empty() => {
                    Some("candidate_count union weighting does not accept explicit weights")
                }
                solverforge_config::UnionWeighting::CandidateCount
                    if children.iter().any(|child| child.contains_provider()) =>
                {
                    Some("candidate_count union weighting requires statically countable children")
                }
                solverforge_config::UnionWeighting::Fixed
                | solverforge_config::UnionWeighting::CandidateCount
                    if !matches!(
                        union.selection_order.unwrap_or_default(),
                        solverforge_config::UnionSelectionOrder::Random
                            | solverforge_config::UnionSelectionOrder::StratifiedRandom
                    ) =>
                {
                    Some("weighted union selection requires random or stratified_random order")
                }
                _ => None,
            };
            if let Some(message) = weighting_error {
                return Err(RuntimeCompileError {
                    path: path.to_string(),
                    kind: RuntimeCompileErrorKind::LocalSearchShape {
                        message: message.to_string(),
                    },
                });
            }
            let children = children
                .into_iter()
                .map(|child| rebase_graph(&mut builder, child))
                .collect();
            builder.push(CompiledSelectorNode::Union {
                selection_order: union.selection_order.unwrap_or_default(),
                weighting: union.weighting.unwrap_or_default(),
                weights: FixedWeights::compile(&union.weights),
                children,
            })
        }
        MoveSelectorConfig::CartesianProductMoveSelector(cartesian) => {
            if cartesian.selectors.len() != 2 {
                return Err(RuntimeCompileError {
                    path: path.to_string(),
                    kind: RuntimeCompileErrorKind::InvalidCartesianArity {
                        actual: cartesian.selectors.len(),
                    },
                });
            }
            let left = compile_selector_with_slots(
                &cartesian.selectors[0],
                default_candidate_order,
                &format!("{path}.selectors[0]"),
                descriptor,
                model,
                SelectorOrigin::Child(&origin, 0),
            )?;
            if left.requires_score_during_move_root() {
                return Err(RuntimeCompileError {
                    path: format!("{path}.selectors[0]"),
                    kind: RuntimeCompileErrorKind::PreviewUnsafeCartesianLeft,
                });
            }
            // Compilation only binds the right child.  The future cursor opens
            // it only after the left preview is legal, preserving deferred
            // provider invocation for nested Cartesian selectors.
            let right = compile_selector_with_slots(
                &cartesian.selectors[1],
                default_candidate_order,
                &format!("{path}.selectors[1]"),
                descriptor,
                model,
                SelectorOrigin::Child(&origin, 1),
            )?;
            let left_root = rebase_graph(&mut builder, left);
            let right_root = rebase_graph(&mut builder, right);
            builder.push(CompiledSelectorNode::Cartesian {
                require_hard_improvement: cartesian.require_hard_improvement,
                left: left_root,
                right: right_root,
            })
        }
    };
    Ok(builder.assemble_graph(root))
}

/* Compiles the grouped-scalar family into either its distinct assignment
node or one generic provider node. Separate function keeps the match arms
uniform. */
