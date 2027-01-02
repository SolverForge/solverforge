use solverforge_config::{PhaseConfig, SolverConfig};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::ParseableScore;

use crate::builder::{RuntimeExtensionPolicy, RuntimeExtensionRegistry};

use super::construction::compile_construction;
use super::default_local_search::DefaultLocalSearchPlan;
use super::defaults::compile_default_runtime_bindings;
use super::executor::PartitionPhases;
use super::graph::{CompiledRuntimeExtension, CompiledRuntimeGraph, CompiledRuntimePhase};
use super::input::{RuntimeGraphInput, RuntimeSource};
use super::local_search::compile_local_search;
use super::score_limits::validate_best_score_limits;
use super::selector_values::validate_selector_values;
use super::types::{RuntimeCompileError, RuntimeCompileErrorKind, RuntimeExtensionKind};
use super::{partition_child_config, RuntimeConfig};

/// Compiles one recursive graph for typed and dynamic runtime slots.
///
/// This is intentionally side-effect free: no solution import, host callback,
/// selector cursor, score calculation, random draw, or trace work occurs here.
pub(crate) fn compile_runtime_graph<S, V, DM, IDM, H>(
    config: SolverConfig,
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
    // Both validators walk the full tree and report root-relative paths.
    validate_best_score_limits::<S::Score>(&config)?;
    validate_selector_values(&config)?;
    let mut policy = AdaptiveCoverage::default();
    let graph = compile_tree(config, source, &mut policy)?;
    if graph.config.search_policy == Some(solverforge_config::SearchPolicy::Adaptive)
        && !policy.found
    {
        return Err(super::local_search::local_search_shape(
            "search_policy",
            if policy.opted_out {
                "all compatible local search phases explicitly set search_policy = \"static\"; remove that override from at least one phase or set the solver policy to static"
            } else if policy.missing_limit && !graph.config.phases.is_empty() {
                "adaptive needs a time or step limit under [termination] for the default local search in a partition"
            } else if policy.missing_limit {
                "adaptive needs a limit under [termination]: without declared phases or a limit, the default local search does not run"
            } else {
                "adaptive needs a random assignment group or a stratified_random union with 2 to 65535 positive fixed or equal weights; otherwise use static"
            },
        ));
    }
    Ok(graph)
}

// A solver-wide request needs one eligible phase across the whole tree.
// A partition may opt out while a sibling still consumes that request.
#[derive(Default)]
struct AdaptiveCoverage {
    found: bool,
    opted_out: bool,
    missing_limit: bool,
}

pub(super) fn compile_subgraph<S, V, DM, IDM, H, C: RuntimeConfig>(
    owned: C,
    source: H,
) -> Result<CompiledRuntimeGraph<S, V, DM, IDM, H, C>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    S::Score: ParseableScore,
    V: Clone,
    DM: Clone,
    IDM: Clone,
    H: RuntimeSource<S, V, DM, IDM>,
{
    compile_tree(owned, source, &mut AdaptiveCoverage::default())
}

fn compile_tree<S, V, DM, IDM, H, C: RuntimeConfig>(
    owned: C,
    source: H,
    policy: &mut AdaptiveCoverage,
) -> Result<CompiledRuntimeGraph<S, V, DM, IDM, H, C>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    S::Score: ParseableScore,
    V: Clone,
    DM: Clone,
    IDM: Clone,
    H: RuntimeSource<S, V, DM, IDM>,
{
    let config = &owned;
    let context = source.input().context();
    let extensions = source.input().extensions();
    if context.seed() != config.root().resolved_random_seed() {
        return Err(RuntimeCompileError {
            path: "runtime_extension_context.random_seed".to_string(),
            kind: RuntimeCompileErrorKind::ContextSeedMismatch {
                config_seed: config.root().resolved_random_seed(),
                context_seed: context.seed(),
            },
        });
    }
    let needs_omitted_local_search = config.phases().is_empty()
        || config.phases().iter().any(|phase| {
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
        config.root().resolved_random_seed(),
    )?;
    let mut phases = if config.phases().is_empty() {
        // Defaults are explicitly retained as a graph node. They are
        // solution-state-sensitive (unassigned elements, owner feasibility),
        // so the future instantiator resolves their child sequence once per
        // solve from this compiled model rather than inventing a static plan.
        vec![CompiledRuntimePhase::DefaultRuntime]
    } else {
        config
            .phases()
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
    let partitions = compile_partition_children(config, source.input(), policy)?;
    use solverforge_config::SearchPolicy::Adaptive;
    let phase_opt_in = config.phases().iter().any(
        |phase| matches!(phase, PhaseConfig::LocalSearch(ls) if ls.search_policy == Some(Adaptive)),
    );
    if config.root().search_policy == Some(Adaptive) || phase_opt_in {
        let default = default_bindings.default_eligible();
        if config.phases().is_empty() && default {
            match default_bindings
                .local_search_policy
                .eligibility::<S>(config.termination())
            {
                super::DefaultLocalSearchEligibility::Eligible => policy.found = true,
                super::DefaultLocalSearchEligibility::IneligibleWithoutEffectiveTermination => {
                    policy.missing_limit = true;
                }
            }
        } else {
            resolve_policy(config, &mut phases, default, policy)?;
        }
    }

    Ok(CompiledRuntimeGraph {
        source,
        config: owned,
        _model: std::marker::PhantomData,
        default_bindings,
        phases,
        partitions,
    })
}

/// Compiles each partitioned phase's child configuration exactly as a
/// partition's solve will, so a child phase that cannot compile fails here,
/// with its path under the partitioned phase, instead of inside a partition.
/// The declarations are kept for the resolved phase plan.
fn compile_partition_children<S, V, DM, IDM, E>(
    config: &impl RuntimeConfig,
    input: &RuntimeGraphInput<S, V, DM, IDM, E>,
    policy: &mut AdaptiveCoverage,
) -> Result<Vec<PartitionPhases<S, V, DM, IDM>>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
    S::Score: ParseableScore,
    V: Clone,
    DM: Clone,
    IDM: Clone,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    let mut partitions = Vec::new();
    for (index, phase) in config.phases().iter().enumerate() {
        let PhaseConfig::PartitionedSearch(partitioned) = phase else {
            continue;
        };
        let child = partition_child_config(config, partitioned);
        let mut graph =
            compile_tree(&child, input, policy).map_err(|error| RuntimeCompileError {
                path: match error.path.strip_prefix("phases") {
                    Some(rest) => format!("phases[{index}].partitioned_search.child_phases{rest}"),
                    None => format!("phases[{index}].partitioned_search.{}", error.path),
                },
                kind: error.kind,
            })?;
        let nested = std::mem::take(&mut graph.partitions);
        partitions.push(PartitionPhases::retain(index, graph, nested));
    }
    Ok(partitions)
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
        CompiledRuntimeExtension::Custom,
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
        CompiledRuntimeExtension::Partitioned,
    ))
}

fn extension_error(path: &str, kind: RuntimeCompileErrorKind) -> RuntimeCompileError {
    RuntimeCompileError {
        path: path.to_string(),
        kind,
    }
}
fn resolve_policy<S, V, DM, IDM>(
    config: &impl RuntimeConfig,
    phases: &mut [CompiledRuntimePhase<S, V, DM, IDM>],
    default: bool,
    policy: &mut AdaptiveCoverage,
) -> Result<(), RuntimeCompileError> {
    use super::graph::{CompiledAcceptorForagerSelector, CompiledLocalSearch};
    use super::local_search::local_search_shape;
    use solverforge_config::SearchPolicy::Adaptive;
    for (i, phase) in config.phases().iter().enumerate() {
        let PhaseConfig::LocalSearch(ls) = phase else {
            continue;
        };
        let eligible = match &phases[i] {
            CompiledRuntimePhase::LocalSearch(CompiledLocalSearch::AcceptorForager {
                selector,
                ..
            }) => match selector {
                CompiledAcceptorForagerSelector::Explicit(graph) => graph.eligible(),
                CompiledAcceptorForagerSelector::OmittedDefault => default,
            },
            _ => false,
        };
        if ls.search_policy.or(config.root().search_policy) != Some(Adaptive) {
            policy.opted_out |= eligible;
            continue;
        }
        if ls.search_policy == Some(Adaptive) && !eligible {
            return Err(local_search_shape(
                &format!("phases[{i}].search_policy"),
                "adaptive needs a random assignment group or a stratified_random union outside Cartesian products with 2 to 65535 positive fixed or equal weights; use static for other orders",
            ));
        }
        if eligible {
            if let CompiledRuntimePhase::LocalSearch(CompiledLocalSearch::AcceptorForager {
                resolved_policy,
                ..
            }) = &mut phases[i]
            {
                *resolved_policy = Some(Adaptive);
            }
            policy.found = true;
        }
    }
    Ok(())
}
