use crate::heuristic::selector::scalar_neighborhood::spec::ScalarNeighborhoodSpec;
use crate::heuristic::selector::scalar_neighborhood::ScalarNeighborhoodKind;
use solverforge_config::{MoveSelectorConfig, SelectionOrder, VariableTargetConfig};
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor, VariableType};

use crate::builder::context::list_access::ListAccessCapability;
use crate::builder::{
    CandidateMetricId, ListVariableSlot, RuntimeModel, ScalarAccessCapability, VariableSlot,
};
use crate::descriptor::{collect_bindings, ResolvedVariableBinding};

use super::executor::contiguous_source_routes;
use super::graph::{CompiledSelectorNode, ListLeafKind};
use super::types::{
    CompiledListSlot, CompiledScalarSlot, RuntimeCapability, RuntimeCompileError,
    RuntimeCompileErrorKind, RuntimeSlotId,
};

pub(crate) fn matching_scalar_slots<S, V, DM, IDM>(
    model: &RuntimeModel<S, V, DM, IDM>,
    target: &VariableTargetConfig,
) -> Vec<(CompiledScalarSlot, bool)>
where
    S: PlanningSolution + 'static,
{
    // Preserve the authoritative `RuntimeModel.variables()` order.  Typed
    // then dynamic concatenation would silently re-order a hybrid model's
    // targetless selector and change candidate order/seeded behavior.
    model
        .variables()
        .iter()
        .enumerate()
        .filter_map(|(index, variable)| match variable {
            VariableSlot::Scalar(slot)
                if slot.matches_target(
                    target.entity_class.as_deref(),
                    target.variable_name.as_deref(),
                ) =>
            {
                let assignment_owned = model.assignment_group_covers_scalar_variable(slot);
                Some((CompiledScalarSlot(index), assignment_owned))
            }
            VariableSlot::DynamicScalar(slot)
                if slot.matches_target(
                    target.entity_class.as_deref(),
                    target.variable_name.as_deref(),
                ) =>
            {
                let assignment_owned = model.assignment_group_covers_dynamic_scalar_variable(slot);
                Some((CompiledScalarSlot(index), assignment_owned))
            }
            VariableSlot::List(_)
            | VariableSlot::DynamicList(_)
            | VariableSlot::Scalar(_)
            | VariableSlot::DynamicScalar(_) => None,
        })
        .collect()
}

/// Freezes the descriptor bindings used by grouped scalar construction.
///
pub(crate) fn resolved_scalar_bindings<S, V, DM, IDM>(
    descriptor: &SolutionDescriptor,
    _model: &RuntimeModel<S, V, DM, IDM>,
) -> Vec<ResolvedVariableBinding<S>>
where
    S: PlanningSolution + 'static,
{
    collect_bindings(descriptor)
        .into_iter()
        .map(ResolvedVariableBinding::new)
        .collect()
}

pub(crate) fn matching_list_slots<S, V, DM, IDM>(
    model: &RuntimeModel<S, V, DM, IDM>,
    descriptor: &SolutionDescriptor,
    target: &VariableTargetConfig,
    path: &str,
) -> Result<Vec<CompiledListSlot<S, V, DM, IDM>>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
{
    ListTarget::Configured(target).matching_slots(model, descriptor, path)
}

pub(super) enum ListTarget<'a> {
    Configured(&'a VariableTargetConfig),
    Exact(&'a RuntimeSlotId),
}

impl ListTarget<'_> {
    fn matching_slots<S, V, DM, IDM>(
        &self,
        model: &RuntimeModel<S, V, DM, IDM>,
        descriptor: &SolutionDescriptor,
        path: &str,
    ) -> Result<Vec<CompiledListSlot<S, V, DM, IDM>>, RuntimeCompileError>
    where
        S: PlanningSolution + 'static,
    {
        let (entity, variable_name) = match self {
            Self::Configured(target) => (
                target.entity_class.as_deref(),
                target.variable_name.as_deref(),
            ),
            Self::Exact(id) => (Some(id.entity_class), Some(id.variable_name)),
        };
        // See `matching_scalar_slots`: a mixed typed/dynamic list model also has
        // one declaration order, and the compiler must retain it exactly.
        let mut matched = Vec::new();
        let mut typed = 0..;
        let mut dynamic = 0..;
        for (declaration, variable) in model.variables().iter().enumerate() {
            // Count before filtering: the policy tables include every list declaration.
            let policy = match variable {
                VariableSlot::List(_) => typed.next().unwrap(),
                VariableSlot::DynamicList(_) => dynamic.next().unwrap(),
                _ => continue,
            };
            match variable {
                VariableSlot::List(slot) if slot.matches_target(entity, variable_name) => {
                    let variable_index = typed_list_variable_index(descriptor, slot, path)?;
                    if let Self::Exact(id) = self {
                        if id.dynamic_identity.is_some()
                            || id.descriptor_index != slot.descriptor_index
                            || id.variable_index != variable_index
                        {
                            continue;
                        }
                    }
                    matched.push(CompiledListSlot::from_static(
                        slot,
                        variable_index,
                        declaration,
                        policy,
                    ));
                }
                VariableSlot::DynamicList(slot) if slot.matches_target(entity, variable_name) => {
                    if let Self::Exact(id) = self {
                        if id.dynamic_identity != Some((slot.entity, slot.variable))
                            || id.descriptor_index != slot.descriptor_index()
                            || id.variable_index != slot.descriptor_variable_index()
                        {
                            continue;
                        }
                    }
                    matched.push(CompiledListSlot::from_dynamic(slot, declaration, policy))
                }
                VariableSlot::Scalar(_)
                | VariableSlot::DynamicScalar(_)
                | VariableSlot::List(_)
                | VariableSlot::DynamicList(_) => {}
            }
        }
        Ok(matched)
    }
}

/// Resolves the real descriptor-local coordinate for a native list slot.
///
/// Native list slots historically stored only their owning descriptor index.
/// Treating the list variable as index zero is unsound whenever the descriptor
/// has another genuine field before it, and it would poison candidate identity
/// and trace provenance.  The descriptor is the one canonical source of this
/// coordinate, so a malformed binding is rejected rather than guessed.
pub(super) fn typed_list_variable_index<S, V, DM, IDM>(
    descriptor: &SolutionDescriptor,
    slot: &ListVariableSlot<S, V, DM, IDM>,
    path: &str,
) -> Result<usize, RuntimeCompileError> {
    let Some(entity) = descriptor.entity_descriptors.get(slot.descriptor_index) else {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::InvalidSlotIdentity {
                message: format!(
                    "native list slot {}.{} refers to missing descriptor {}",
                    slot.entity_type_name, slot.variable_name, slot.descriptor_index
                ),
            },
        });
    };
    if entity.type_name != slot.entity_type_name {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::InvalidSlotIdentity {
                message: format!(
                    "native list slot {}.{} is bound to descriptor {} ({})",
                    slot.entity_type_name,
                    slot.variable_name,
                    slot.descriptor_index,
                    entity.type_name
                ),
            },
        });
    }
    let Some((variable_index, variable)) = entity
        .variable_descriptors
        .iter()
        .enumerate()
        .find(|(_, variable)| variable.name == slot.variable_name)
    else {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::InvalidSlotIdentity {
                message: format!(
                    "native list slot {}.{} has no descriptor variable",
                    slot.entity_type_name, slot.variable_name
                ),
            },
        });
    };
    if variable.variable_type != VariableType::List {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::InvalidSlotIdentity {
                message: format!(
                    "native list slot {}.{} resolves to a non-list descriptor variable",
                    slot.entity_type_name, slot.variable_name
                ),
            },
        });
    }
    Ok(variable_index)
}

pub(super) fn require_scalar_slots(
    slots: Vec<(CompiledScalarSlot, bool)>,
    target: &VariableTargetConfig,
    path: &str,
) -> Result<Vec<(CompiledScalarSlot, bool)>, RuntimeCompileError> {
    if slots.is_empty() {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::NoMatchingScalarSlot {
                target: target.clone(),
            },
        });
    }
    Ok(slots)
}

pub(super) fn require_list_slots<S, V, DM, IDM>(
    slots: Vec<CompiledListSlot<S, V, DM, IDM>>,
    target: &VariableTargetConfig,
    path: &str,
) -> Result<Vec<CompiledListSlot<S, V, DM, IDM>>, RuntimeCompileError> {
    if slots.is_empty() {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::NoMatchingListSlot {
                target: target.clone(),
            },
        });
    }
    Ok(slots)
}

pub(super) fn reject_assignment_owned_scalars<S, V, DM, IDM>(
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    slots: &[(CompiledScalarSlot, bool)],
    path: &str,
) -> Result<(), RuntimeCompileError> {
    if let Some((slot, _)) = slots.iter().find(|(_, assignment_owned)| *assignment_owned) {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::AssignmentOwnedScalar {
                slot: slot.bind(providers).id(),
            },
        });
    }
    Ok(())
}

pub(super) fn require_scalar_capability<S, V, DM, IDM>(
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    slots: &[CompiledScalarSlot],
    capability: RuntimeCapability,
    path: &str,
) -> Result<(), RuntimeCompileError> {
    let scalar_capability = match capability {
        RuntimeCapability::ScalarCandidates => ScalarAccessCapability::Candidates,
        RuntimeCapability::ScalarNearbyValue => ScalarAccessCapability::NearbyValue,
        RuntimeCapability::ScalarNearbyEntity => ScalarAccessCapability::NearbyEntity,
        RuntimeCapability::ScalarEntityOrder => ScalarAccessCapability::ConstructionEntityOrder,
        RuntimeCapability::ScalarValueOrder => ScalarAccessCapability::ConstructionValueOrder,
        _ => unreachable!("scalar capability validation received a list capability"),
    };
    if let Some(slot) = slots
        .iter()
        .find(|slot| !slot.bind(providers).has_capability(scalar_capability))
    {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::MissingCapability {
                slot: slot.bind(providers).id(),
                capability,
            },
        });
    }
    Ok(())
}

pub(super) fn require_list_capability<S, V, DM, IDM>(
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    slots: &[CompiledListSlot<S, V, DM, IDM>],
    capability: RuntimeCapability,
    path: &str,
) -> Result<(), RuntimeCompileError> {
    let access_capability = match capability {
        RuntimeCapability::ListSet => ListAccessCapability::Set,
        RuntimeCapability::ListReverse => ListAccessCapability::Reverse,
        RuntimeCapability::ListSublist => ListAccessCapability::Sublist,
        RuntimeCapability::ListPrecedence => ListAccessCapability::Precedence,
        RuntimeCapability::ListCrossPositionDistance => ListAccessCapability::CrossPositionDistance,
        RuntimeCapability::ListIntraPositionDistance => ListAccessCapability::IntraPositionDistance,
        RuntimeCapability::ListRoute => ListAccessCapability::Route,
        RuntimeCapability::ListSavings => ListAccessCapability::Savings,
        RuntimeCapability::ListSavingsNeighbors => ListAccessCapability::SavingsNeighbors,
        RuntimeCapability::ListElementGroups => ListAccessCapability::ElementGroups,
        _ => unreachable!("list capability validation received a scalar capability"),
    };
    if let Some(slot) = slots
        .iter()
        .find(|slot| !slot.bind(providers).supports(access_capability))
    {
        return Err(RuntimeCompileError {
            path: path.to_string(),
            kind: RuntimeCompileErrorKind::MissingCapability {
                slot: slot.identity(),
                capability,
            },
        });
    }
    Ok(())
}

pub(super) enum ScalarTarget<'a> {
    Configured(&'a VariableTargetConfig),
    Exact(CompiledScalarSlot),
}

pub(super) fn compile_scalar_leaf<S, V, DM, IDM>(
    kind: ScalarNeighborhoodKind,
    config: &MoveSelectorConfig,
    candidate_order: SelectionOrder,
    candidate_metric: Option<CandidateMetricId>,
    target: ScalarTarget<'_>,
    path: &str,
    model: &RuntimeModel<S, V, DM, IDM>,
) -> Result<CompiledSelectorNode<S, V, DM, IDM>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
{
    let slots = match target {
        ScalarTarget::Exact(slot) => vec![slot],
        ScalarTarget::Configured(target) => {
            let matched = require_scalar_slots(matching_scalar_slots(model, target), target, path)?;
            reject_assignment_owned_scalars(model.providers(), &matched, path)?;
            matched
                .into_iter()
                .map(|(slot, _)| slot)
                .collect::<Vec<_>>()
        }
    };

    let required = match kind {
        ScalarNeighborhoodKind::Change
        | ScalarNeighborhoodKind::PillarChange
        | ScalarNeighborhoodKind::PillarSwap
        | ScalarNeighborhoodKind::RuinRecreate => Some(RuntimeCapability::ScalarCandidates),
        ScalarNeighborhoodKind::NearbyChange => Some(RuntimeCapability::ScalarNearbyValue),
        ScalarNeighborhoodKind::NearbySwap => Some(RuntimeCapability::ScalarNearbyEntity),
        ScalarNeighborhoodKind::Swap => None,
    };
    if let Some(capability) = required {
        require_scalar_capability(model.providers(), &slots, capability, path)?;
    }

    let spec =
        ScalarNeighborhoodSpec::from_config(kind, config).map_err(|error| RuntimeCompileError {
            path: path.to_owned(),
            kind: RuntimeCompileErrorKind::InvalidValue {
                message: error.to_string(),
            },
        })?;
    Ok(CompiledSelectorNode::Scalar {
        spec,
        candidate_order,
        candidate_metric,
        slots,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_list_leaf<S, V, DM, IDM>(
    kind: ListLeafKind,
    config: &MoveSelectorConfig,
    candidate_order: SelectionOrder,
    candidate_metric: Option<CandidateMetricId>,
    target: ListTarget<'_>,
    path: &str,
    descriptor: &SolutionDescriptor,
    model: &RuntimeModel<S, V, DM, IDM>,
) -> Result<CompiledSelectorNode<S, V, DM, IDM>, RuntimeCompileError>
where
    S: PlanningSolution + 'static,
{
    let slots = target.matching_slots(model, descriptor, path)?;
    let slots = match target {
        ListTarget::Configured(config) => require_list_slots(slots, config, path)?,
        ListTarget::Exact(id) if slots.is_empty() => {
            return Err(RuntimeCompileError {
                path: path.to_string(),
                kind: RuntimeCompileErrorKind::NoMatchingListSlot {
                    target: super::default_local_search::target_for(id),
                },
            })
        }
        ListTarget::Exact(_) => slots,
    };
    let mut required = Vec::new();
    match kind {
        ListLeafKind::Change => {}
        ListLeafKind::Ruin => {
            if let MoveSelectorConfig::ListRuinMoveSelector(ruin) = config {
                if ruin.max_member_distance.is_some() || ruin.max_group_owners.is_some() {
                    required.push(RuntimeCapability::ListElementGroups);
                }
                if contiguous_source_routes(ruin).is_some_and(|routes| routes.get() > 1) {
                    required.push(RuntimeCapability::ListCrossPositionDistance);
                }
            }
        }
        ListLeafKind::GroupChange | ListLeafKind::GroupSwap => {
            required.push(RuntimeCapability::ListElementGroups)
        }
        ListLeafKind::NearbyChange => {
            required.push(RuntimeCapability::ListCrossPositionDistance);
        }
        ListLeafKind::Swap => required.push(RuntimeCapability::ListSet),
        ListLeafKind::Permute | ListLeafKind::SublistChange | ListLeafKind::SublistSwap => {
            required.push(RuntimeCapability::ListSublist)
        }
        ListLeafKind::Precedence => {
            required.extend([
                RuntimeCapability::ListPrecedence,
                RuntimeCapability::ListSet,
                RuntimeCapability::ListReverse,
                RuntimeCapability::ListSublist,
            ]);
        }
        ListLeafKind::NearbySwap => {
            required.extend([
                RuntimeCapability::ListCrossPositionDistance,
                RuntimeCapability::ListSet,
            ]);
        }
        ListLeafKind::Reverse => required.push(RuntimeCapability::ListReverse),
        ListLeafKind::KOpt => {
            required.push(RuntimeCapability::ListReverse);
            if matches!(config, MoveSelectorConfig::KOptMoveSelector(kopt) if kopt.max_nearby > 0) {
                required.push(RuntimeCapability::ListIntraPositionDistance);
            }
        }
    }
    for capability in required {
        require_list_capability(model.providers(), &slots, capability, path)?;
    }

    let spec = super::executor::RuntimeListNeighborhoodSpec::from_config(kind, config).map_err(
        |error| RuntimeCompileError {
            path: path.to_owned(),
            kind: RuntimeCompileErrorKind::InvalidValue {
                message: error.to_string(),
            },
        },
    )?;
    Ok(CompiledSelectorNode::List {
        kind,
        spec,
        candidate_order,
        candidate_metric,
        slots,
    })
}
