use solverforge_config::{PhaseConfig, SolverConfig};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::ParseableScore;

use crate::builder::{RuntimeExtensionPolicy, RuntimeExtensionRegistry};

use super::construction::compile_construction;
use super::default_local_search::DefaultLocalSearchPlan;
use super::defaults::compile_default_runtime_bindings;
use super::graph::{CompiledRuntimeExtension, CompiledRuntimeGraph, CompiledRuntimePhase};
use super::input::{RuntimeGraphInput, RuntimeSource};
use super::local_search::compile_local_search;
use super::partitioned::partition_child_config;
use super::score_limits::validate_best_score_limits;
use super::selector_values::validate_selector_values;
use super::types::{RuntimeCompileError, RuntimeCompileErrorKind, RuntimeExtensionKind};

/// Compiles one recursive graph for typed and dynamic runtime slots.
///
/// This is intentionally side-effect free: no solution import, host callback,
/// selector cursor, score calculation, random draw, or trace work occurs here.
pub(crate) fn compile_runtime_graph<S, V, DM, IDM, H>(
    config: &SolverConfig,
    source: H,
) -> Result<CompiledRuntimeGraph<S, V, DM, IDM, H>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    S::Score: ParseableScore,
    V: Clone,
    DM: Clone,
    IDM: Clone,
    H: RuntimeSource<S, V, DM, IDM>,
{
    let mut found = false;
    let graph = compile_subgraph(config, source, &mut found)?;
    if config.search_policy == Some(solverforge_config::SearchPolicy::Adaptive) && !found {
        return Err(super::local_search::local_search_shape(
            "search_policy",
            "adaptive needs a random assignment group or a stratified_random union with 2 to 65535 positive fixed or equal weights; otherwise use static",
        ));
    }
    Ok(graph)
}

// A solver-wide request needs one eligible phase across the whole tree.
// A partition may opt out while a sibling still consumes that request.
pub(super) fn compile_subgraph<S, V, DM, IDM, H>(
    config: &SolverConfig,
    source: H,
    found: &mut bool,
) -> Result<CompiledRuntimeGraph<S, V, DM, IDM, H>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    S::Score: ParseableScore,
    V: Clone,
    DM: Clone,
    IDM: Clone,
    H: RuntimeSource<S, V, DM, IDM>,
{
    validate_best_score_limits::<S::Score>(config)?;
    validate_selector_values(config)?;
    let context = source.input().context();
    let extensions = source.input().extensions();
    if context.seed() != config.resolved_random_seed() {
        return Err(RuntimeCompileError {
            path: "runtime_extension_context.random_seed".to_string(),
            kind: RuntimeCompileErrorKind::ContextSeedMismatch {
                config_seed: config.resolved_random_seed(),
                context_seed: context.seed(),
            },
        });
    }
    let needs_omitted_local_search = config.phases.is_empty()
        || config.phases.iter().any(|phase| {
            matches!(
                phase,
                PhaseConfig::LocalSearch(local_search)
                    if local_search.local_search_type == solverforge_config::LocalSearchType::AcceptorForager
                        && local_search.move_selector.is_none()
            )
        });
    let default_bindings = compile_default_runtime_bindings(
        context.descriptor(),
        context.model(),
        needs_omitted_local_search,
        config.resolved_random_seed(),
    )?;
    let mut phases = if config.phases.is_empty() {
        // Defaults are explicitly retained as a graph node. They are
        // solution-state-sensitive (unassigned elements, owner feasibility),
        // so the future instantiator resolves their child sequence once per
        // solve from this compiled model rather than inventing a static plan.
        vec![CompiledRuntimePhase::DefaultRuntime]
    } else {
        config
            .phases
            .iter()
            .enumerate()
            .map(|(index, phase)| {
                compile_phase(
                    phase,
                    &format!("phases[{index}]"),
                    context.descriptor(),
                    context.model(),
                    extensions,
                    default_bindings.local_search_plan.as_ref(),
                )
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    validate_partition_children(config, source.input(), found)?;
    use solverforge_config::SearchPolicy::Adaptive;
    let phase_opt_in = config.phases.iter().any(
        |phase| matches!(phase, PhaseConfig::LocalSearch(ls) if ls.search_policy == Some(Adaptive)),
    );
    if config.search_policy == Some(Adaptive) || phase_opt_in {
        let assignment = |name: &str| {
            context
                .model()
                .scalar_groups()
                .iter()
                .any(|g| g.group_name == name && g.is_assignment())
        };
        let eligible_default = default_bindings
            .local_search_plan
            .as_ref()
            .is_some_and(|p| {
                (2..=65535).contains(&p.selectors.len())
                    || p.selectors
                        .iter()
                        .any(|s| eligible_union(&s.config, &assignment))
            })
            && (!config.phases.is_empty()
                || matches!(
                    default_bindings
                        .local_search_policy
                        .eligibility::<S>(config),
                    super::DefaultLocalSearchEligibility::Eligible
                ));
        *found |= resolve_policy(config, &mut phases, eligible_default, &assignment)?;
    }

    Ok(CompiledRuntimeGraph {
        source,
        config: config.clone(),
        _model: std::marker::PhantomData,
        default_bindings,
        phases,
    })
}

/// Compiles each partitioned phase's child configuration exactly as a
/// partition's solve will, so a child phase that cannot compile fails here,
/// with its path under the partitioned phase, instead of inside a partition.
fn validate_partition_children<S, V, DM, IDM, E>(
    config: &SolverConfig,
    input: &RuntimeGraphInput<S, V, DM, IDM, E>,
    found: &mut bool,
) -> Result<(), RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    S::Score: ParseableScore,
    V: Clone,
    DM: Clone,
    IDM: Clone,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    for (index, phase) in config.phases.iter().enumerate() {
        let PhaseConfig::PartitionedSearch(partitioned) = phase else {
            continue;
        };
        compile_subgraph(&partition_child_config(config, partitioned), input, found).map_err(
            |error| RuntimeCompileError {
                path: match error.path.strip_prefix("phases") {
                    Some(rest) => format!("phases[{index}].partitioned_search.child_phases{rest}"),
                    None => format!("phases[{index}].partitioned_search.{}", error.path),
                },
                kind: error.kind,
            },
        )?;
    }
    Ok(())
}

pub(super) fn compile_phase<S, V, DM, IDM, E>(
    phase: &PhaseConfig,
    path: &str,
    descriptor: &solverforge_core::domain::SolutionDescriptor,
    model: &crate::builder::RuntimeModel<S, V, DM, IDM>,
    extensions: &E,
    default_local_search: Option<&DefaultLocalSearchPlan>,
) -> Result<CompiledRuntimePhase<S, V, DM, IDM>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    V: Clone,
    DM: Clone,
    IDM: Clone,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    match phase {
        PhaseConfig::ConstructionHeuristic(config) => Ok(CompiledRuntimePhase::Construction(
            compile_construction(config, &format!("{path}.construction"), descriptor, model)?,
        )),
        PhaseConfig::LocalSearch(config) => {
            Ok(CompiledRuntimePhase::LocalSearch(compile_local_search(
                config,
                &format!("{path}.local_search"),
                descriptor,
                model,
                default_local_search,
            )?))
        }
        PhaseConfig::PartitionedSearch(config) => {
            compile_partitioned_extension(path, config, extensions)
        }
        PhaseConfig::Custom(config) => compile_custom_extension(path, &config.name, extensions),
    }
}

fn compile_custom_extension<S, V, DM, IDM, E>(
    path: &str,
    name: &str,
    extensions: &E,
) -> Result<CompiledRuntimePhase<S, V, DM, IDM>, RuntimeCompileError>
where
    S: PlanningSolution,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    if name.is_empty() {
        return Err(extension_error(
            path,
            RuntimeCompileErrorKind::MissingCustomExtensionName,
        ));
    }
    if extensions.policy() == RuntimeExtensionPolicy::Dynamic {
        return Err(extension_error(
            path,
            RuntimeCompileErrorKind::UnsupportedDynamicExtension {
                extension: RuntimeExtensionKind::Custom,
            },
        ));
    }
    if !extensions.contains_custom(name) {
        return Err(extension_error(
            path,
            RuntimeCompileErrorKind::UnregisteredTypedCustomExtension {
                name: name.to_string(),
            },
        ));
    }
    Ok(CompiledRuntimePhase::Extension(
        CompiledRuntimeExtension::Custom {
            name: name.to_string(),
        },
    ))
}

fn compile_partitioned_extension<S, V, DM, IDM, E>(
    path: &str,
    config: &solverforge_config::PartitionedSearchConfig,
    extensions: &E,
) -> Result<CompiledRuntimePhase<S, V, DM, IDM>, RuntimeCompileError>
where
    S: PlanningSolution,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    let Some(name) = config
        .partitioner
        .as_deref()
        .filter(|name| !name.is_empty())
    else {
        return Err(extension_error(
            path,
            RuntimeCompileErrorKind::MissingPartitionerName,
        ));
    };
    if extensions.policy() == RuntimeExtensionPolicy::Dynamic {
        return Err(extension_error(
            path,
            RuntimeCompileErrorKind::UnsupportedDynamicExtension {
                extension: RuntimeExtensionKind::Partitioned,
            },
        ));
    }
    if !extensions.contains_partitioner(name) {
        return Err(extension_error(
            path,
            RuntimeCompileErrorKind::UnregisteredTypedPartitioner {
                name: name.to_string(),
            },
        ));
    }
    Ok(CompiledRuntimePhase::Extension(
        CompiledRuntimeExtension::Partitioned {
            name: name.to_string(),
            config: config.clone(),
        },
    ))
}

fn extension_error(path: &str, kind: RuntimeCompileErrorKind) -> RuntimeCompileError {
    RuntimeCompileError {
        path: path.to_string(),
        kind,
    }
}
fn resolve_policy<S, V, DM, IDM>(
    config: &SolverConfig,
    phases: &mut [CompiledRuntimePhase<S, V, DM, IDM>],
    default: bool,
    assignment: &impl Fn(&str) -> bool,
) -> Result<bool, RuntimeCompileError> {
    use super::local_search::local_search_shape;
    use solverforge_config::{LocalSearchType, SearchPolicy::Adaptive};
    let mut found = config.phases.is_empty() && default;
    for (i, phase) in config.phases.iter().enumerate() {
        let PhaseConfig::LocalSearch(ls) = phase else {
            continue;
        };
        if ls.search_policy.or(config.search_policy) != Some(Adaptive) {
            continue;
        }
        let eligible = ls.local_search_type == LocalSearchType::AcceptorForager
            && ls
                .move_selector
                .as_ref()
                .map_or(default, |s| eligible_union(s, assignment));
        if ls.search_policy == Some(Adaptive) && !eligible {
            return Err(local_search_shape(
                &format!("phases[{i}].search_policy"),
                "adaptive needs a random assignment group or a stratified_random union outside Cartesian products with 2 to 65535 positive fixed or equal weights; use static for other orders",
            ));
        }
        if eligible {
            if let CompiledRuntimePhase::LocalSearch(
                super::graph::CompiledLocalSearch::AcceptorForager {
                    config: resolved, ..
                },
            ) = &mut phases[i]
            {
                resolved.search_policy = Some(Adaptive);
            }
            found = true;
        }
    }
    Ok(found)
}

fn eligible_union(
    selector: &solverforge_config::MoveSelectorConfig,
    assignment: &impl Fn(&str) -> bool,
) -> bool {
    use solverforge_config::{MoveSelectorConfig, UnionSelectionOrder, UnionWeighting};
    match selector {
        MoveSelectorConfig::GroupedScalarMoveSelector(group) => {
            assignment(&group.group_name)
                && matches!(
                    group.selection_order,
                    None | Some(
                        solverforge_config::SelectionOrder::Random
                            | solverforge_config::SelectionOrder::Shuffled
                    )
                )
        }
        MoveSelectorConfig::LimitedNeighborhood(limit) => {
            eligible_union(&limit.selector, assignment)
        }
        MoveSelectorConfig::UnionMoveSelector(u) => {
            let enabled = |i: usize| {
                u.weighting.unwrap_or_default() != UnionWeighting::Fixed || u.weights[i] != 0
            };
            let count = (0..u.selectors.len()).filter(|&i| enabled(i)).count();
            (u.selection_order.unwrap_or_default() == UnionSelectionOrder::StratifiedRandom
                && u.weighting.unwrap_or_default() != UnionWeighting::CandidateCount
                && (2..=65535).contains(&count))
                || u.selectors
                    .iter()
                    .enumerate()
                    .any(|(i, s)| enabled(i) && eligible_union(s, assignment))
        }
        _ => false,
    }
}
