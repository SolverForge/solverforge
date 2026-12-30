//! Compile-time binding metadata for [`RuntimeListSlot`](super::RuntimeListSlot).
//!
//! Physical list access stays in `runtime_list.rs`; this companion keeps
//! descriptor identity, frozen savings policy, and structural capability
//! validation together so execution has no schema discovery work.

use solverforge_core::domain::DynamicListVariableSlot;

use super::list_access::ListAccessCapability;

use super::runtime_list_metadata_policy::StaticListMetadataBindings;
use super::runtime_list_route_policy::{RuntimeDynamicListSlot, StaticRouteBindings};
use super::{
    ConstructionOrderPolicy, ElementGroupPolicy, ListVariableSlot, OwnershipPolicy,
    PrecedencePolicy, RouteFeasibilityPolicy, RouteReadPolicy, RouteReplacePolicy, RuntimeListSlot,
    RuntimeScalarSlotId, SavingsMetricClassPolicy,
};

use super::runtime_list_route_policy::DynamicListPolicies;
use super::{ProviderStorage, VariableSlot};
use crate::runtime::compiler::executor::ListMoveHooks;

struct StaticPolicies<S, V> {
    route_bindings: StaticRouteBindings<S>,
    metadata_bindings: StaticListMetadataBindings<S, V>,
    hooks: ListMoveHooks<S, V>,
}

/// Separate dense tables keep dynamic declarations free of static hook storage.
pub(super) struct FrozenLists<S, V> {
    typed: Vec<StaticPolicies<S, V>>,
    dynamic: Vec<DynamicListPolicies>,
}
impl<S, V> FrozenLists<S, V> {
    pub(super) fn freeze<DM, IDM>(variables: &[VariableSlot<S, V, DM, IDM>]) -> Self {
        let (typed_count, dynamic_count) =
            variables
                .iter()
                .fold((0, 0), |(typed, dynamic), slot| match slot {
                    VariableSlot::List(_) => (typed + 1, dynamic),
                    VariableSlot::DynamicList(_) => (typed, dynamic + 1),
                    _ => (typed, dynamic),
                });
        let mut typed = Vec::with_capacity(typed_count);
        let mut dynamic = Vec::with_capacity(dynamic_count);
        for variable in variables {
            match variable {
                VariableSlot::List(slot) => typed.push(StaticPolicies {
                    route_bindings: StaticRouteBindings::from_slot(slot),
                    metadata_bindings: StaticListMetadataBindings::from_slot(slot),
                    hooks: ListMoveHooks::new(slot),
                }),
                VariableSlot::DynamicList(slot) => dynamic.push(DynamicListPolicies::new(slot)),
                _ => {}
            }
        }
        Self { typed, dynamic }
    }
}

/// The declaration and its list-only policy row are independent of phase filtering.
#[derive(Debug)]
pub(crate) struct CompiledListSlot<S, V, DM, IDM> {
    pub(crate) declaration: usize,
    pub(crate) policy: usize,
    pub(crate) variable_index: usize,
    pub(crate) descriptor_index: usize,
    pub(crate) variable_name: &'static str,
    entity_class: &'static str,
    dynamic_identity: Option<(
        solverforge_core::domain::EntityClassId,
        solverforge_core::domain::VariableId,
    )>,
    model: std::marker::PhantomData<fn() -> (S, V, DM, IDM)>,
}
impl<S, V, DM, IDM> Copy for CompiledListSlot<S, V, DM, IDM> {}
impl<S, V, DM, IDM> Clone for CompiledListSlot<S, V, DM, IDM> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S, V, DM, IDM> CompiledListSlot<S, V, DM, IDM> {
    pub(crate) fn from_static(
        slot: &ListVariableSlot<S, V, DM, IDM>,
        variable_index: usize,
        declaration: usize,
        policy: usize,
    ) -> Self {
        Self {
            declaration,
            policy,
            variable_index,
            descriptor_index: slot.descriptor_index,
            variable_name: slot.variable_name,
            entity_class: slot.entity_type_name,
            dynamic_identity: None,
            model: std::marker::PhantomData,
        }
    }
    pub(crate) fn from_dynamic(
        slot: &DynamicListVariableSlot<S>,
        declaration: usize,
        policy: usize,
    ) -> Self {
        Self {
            declaration,
            policy,
            variable_index: slot.descriptor_variable_index(),
            descriptor_index: slot.descriptor_index(),
            variable_name: slot.variable_name,
            entity_class: slot.entity_type_name,
            dynamic_identity: Some((slot.entity, slot.variable)),
            model: std::marker::PhantomData,
        }
    }
    pub(crate) fn identity(&self) -> RuntimeScalarSlotId {
        RuntimeScalarSlotId {
            descriptor_index: self.descriptor_index,
            variable_index: self.variable_index,
            entity_class: self.entity_class,
            variable_name: self.variable_name,
            dynamic_identity: self.dynamic_identity,
        }
    }
    pub(crate) fn bind<'a>(
        &self,
        providers: &'a ProviderStorage<S, V, DM, IDM>,
    ) -> RuntimeListSlot<'a, S, V, DM, IDM> {
        match &providers.variables[self.declaration] {
            VariableSlot::List(slot) => {
                let policies = &providers.lists.typed[self.policy];
                RuntimeListSlot::Static {
                    slot,
                    variable_index: self.variable_index,
                    route_bindings: &policies.route_bindings,
                    metadata_bindings: &policies.metadata_bindings,
                    hooks: &policies.hooks,
                }
            }
            VariableSlot::DynamicList(slot) => RuntimeListSlot::Dynamic(RuntimeDynamicListSlot {
                slot,
                policies: &providers.lists.dynamic[self.policy],
            }),
            _ => unreachable!("list declaration must match its frozen policies"),
        }
    }
}
impl<S, V, DM, IDM> RuntimeListSlot<'_, S, V, DM, IDM> {
    pub(crate) fn savings_metric_class_policy(&self) -> SavingsMetricClassPolicy {
        match self {
            Self::Static { route_bindings, .. } => route_bindings.metric_class_policy,
            Self::Dynamic(slot) => slot.policies.savings_metric_class_policy(),
        }
    }

    /// Whether savings feasibility is declared shared by every owner of one
    /// savings metric class. Host-language metadata never declares it.
    pub(crate) fn savings_feasible_shared_by_metric_class(&self) -> bool {
        match self {
            Self::Static { route_bindings, .. } => {
                route_bindings.savings_feasible_shared_by_metric_class
            }
            Self::Dynamic(_) => false,
        }
    }

    /// The nearest-neighbour hook bounded Clarke-Wright savings use.
    /// Host-language metadata never declares one.
    pub(crate) fn savings_neighbors_fn(
        &self,
    ) -> Option<fn(&S, usize, &[usize], usize, &mut Vec<usize>)> {
        match self {
            Self::Static { slot, .. } => slot.savings_neighbors_fn,
            Self::Dynamic(_) => None,
        }
    }

    pub(crate) fn route_read_policy(&self) -> RouteReadPolicy {
        match self {
            Self::Static { route_bindings, .. } => route_bindings.read_policy,
            Self::Dynamic(slot) => slot.policies.route_read_policy(),
        }
    }

    pub(crate) fn route_replace_policy(&self) -> RouteReplacePolicy {
        match self {
            Self::Static { route_bindings, .. } => route_bindings.replace_policy,
            Self::Dynamic(slot) => slot.policies.route_replace_policy(),
        }
    }

    pub(crate) fn route_feasibility_policy(&self) -> RouteFeasibilityPolicy {
        match self {
            Self::Static { route_bindings, .. } => route_bindings.feasibility_policy,
            Self::Dynamic(slot) => slot.policies.route_feasibility_policy(),
        }
    }

    pub(crate) fn ownership_policy(&self) -> OwnershipPolicy {
        match self {
            Self::Static {
                metadata_bindings, ..
            } => metadata_bindings.ownership_policy,
            Self::Dynamic(slot) => slot.policies.ownership_policy(),
        }
    }

    pub(crate) fn construction_order_policy(&self) -> ConstructionOrderPolicy {
        match self {
            Self::Static {
                metadata_bindings, ..
            } => metadata_bindings.construction_order_policy,
            Self::Dynamic(slot) => slot.policies.construction_order_policy(),
        }
    }

    pub(crate) fn precedence_policy(&self) -> PrecedencePolicy {
        match self {
            Self::Static {
                metadata_bindings, ..
            } => metadata_bindings.precedence_policy,
            Self::Dynamic(slot) => slot.policies.precedence_policy(),
        }
    }

    /// Element groups are a typed list feature: dynamic slots declare none.
    pub(crate) fn element_group_policy(&self) -> ElementGroupPolicy {
        match self {
            Self::Static {
                metadata_bindings, ..
            } => metadata_bindings.element_group_policy,
            Self::Dynamic(_) => ElementGroupPolicy::Absent,
        }
    }

    pub(crate) fn identity(&self) -> RuntimeScalarSlotId {
        match self {
            Self::Static {
                slot,
                variable_index,
                ..
            } => RuntimeScalarSlotId {
                descriptor_index: slot.descriptor_index,
                variable_index: *variable_index,
                entity_class: slot.entity_type_name,
                variable_name: slot.variable_name,
                dynamic_identity: None,
            },
            Self::Dynamic(slot) => RuntimeScalarSlotId {
                descriptor_index: slot.descriptor_index(),
                variable_index: slot.descriptor_variable_index(),
                entity_class: slot.entity_type_name,
                variable_name: slot.variable_name,
                dynamic_identity: Some((slot.entity, slot.variable)),
            },
        }
    }

    /// Answers a structural access/metadata requirement without opening a
    /// cursor or touching a solution. The compiler calls this once while
    /// freezing a graph; execution never substitutes a weaker operation.
    pub(crate) fn supports(&self, capability: ListAccessCapability) -> bool {
        match self {
            Self::Static {
                route_bindings,
                metadata_bindings,
                ..
            } => match capability {
                ListAccessCapability::Set
                | ListAccessCapability::Reverse
                | ListAccessCapability::Sublist
                | ListAccessCapability::CrossPositionDistance
                | ListAccessCapability::IntraPositionDistance => true,
                ListAccessCapability::Replace => route_bindings.supports_replace(),
                ListAccessCapability::ElementOwner => {
                    metadata_bindings.ownership_policy.is_explicit()
                }
                ListAccessCapability::ConstructionOrderKey => {
                    metadata_bindings.construction_order_policy.is_explicit()
                }
                ListAccessCapability::Precedence => {
                    metadata_bindings.precedence_policy.is_explicit()
                }
                ListAccessCapability::Route => route_bindings.supports_route(),
                ListAccessCapability::Savings => route_bindings.supports_savings(),
                ListAccessCapability::SavingsNeighbors => self.savings_neighbors_fn().is_some(),
                ListAccessCapability::ElementGroups => {
                    metadata_bindings.element_group_policy.is_explicit()
                }
            },
            Self::Dynamic(slot) => {
                let access = slot.access_capabilities();
                let metadata = slot.metadata_capabilities().unwrap_or_default();
                match capability {
                    ListAccessCapability::Set => access.set,
                    ListAccessCapability::Replace => {
                        slot.policies.route_replace_policy().is_available()
                    }
                    ListAccessCapability::Reverse => access.reverse,
                    ListAccessCapability::Sublist => access.sublist,
                    ListAccessCapability::ElementOwner => {
                        slot.policies.ownership_policy().is_explicit()
                    }
                    ListAccessCapability::ConstructionOrderKey => {
                        slot.policies.construction_order_policy().is_explicit()
                    }
                    ListAccessCapability::Precedence => {
                        slot.policies.precedence_policy().is_explicit()
                    }
                    ListAccessCapability::CrossPositionDistance => metadata.cross_position_distance,
                    ListAccessCapability::IntraPositionDistance => metadata.intra_position_distance,
                    ListAccessCapability::Route => {
                        slot.policies.route_read_policy().is_available()
                            && slot.policies.route_replace_policy().is_available()
                            && metadata.route
                            && slot
                                .policies
                                .route_feasibility_policy()
                                .is_dynamic_explicit()
                    }
                    ListAccessCapability::Savings => {
                        slot.policies.route_replace_policy().is_available()
                            && metadata.savings
                            && slot
                                .policies
                                .savings_metric_class_policy()
                                .is_dynamic_explicit()
                    }
                    ListAccessCapability::SavingsNeighbors
                    | ListAccessCapability::ElementGroups => false,
                }
            }
        }
    }
}
#[cfg(test)]
pub(crate) struct ListFixture<S, V, DM, IDM> {
    pub(crate) providers: ProviderStorage<S, V, DM, IDM>,
    pub(crate) compiled: CompiledListSlot<S, V, DM, IDM>,
}
#[cfg(test)]
impl<S, V, DM, IDM> ListFixture<S, V, DM, IDM> {
    pub(crate) fn from_static(slot: ListVariableSlot<S, V, DM, IDM>, index: usize) -> Self {
        let compiled = CompiledListSlot::from_static(&slot, index, 0, 0);
        Self {
            providers: super::RuntimeModel::new(vec![VariableSlot::List(slot)]).into_providers(),
            compiled,
        }
    }
    pub(crate) fn from_dynamic(mut slot: DynamicListVariableSlot<S>) -> Self {
        use solverforge_core::domain::{EntityDescriptor, SolutionDescriptor, VariableDescriptor};
        use std::any::TypeId;
        if !slot.is_descriptor_resolved() {
            let descriptor = SolutionDescriptor::new("Fixture", TypeId::of::<()>()).with_entity(
                EntityDescriptor::new(slot.entity_type_name, TypeId::of::<Vec<usize>>(), "rows")
                    .with_logical_id(slot.entity)
                    .with_variable(
                        VariableDescriptor::list(slot.variable_name).with_logical_id(slot.variable),
                    ),
            );
            slot.resolve_descriptor_index(&descriptor).unwrap();
        }
        let compiled = CompiledListSlot::from_dynamic(&slot, 0, 0);
        Self {
            providers: super::RuntimeModel::new(vec![VariableSlot::DynamicList(slot)])
                .into_providers(),
            compiled,
        }
    }
    pub(crate) fn collect(
        mut slots: Vec<Self>,
    ) -> (
        ProviderStorage<S, V, DM, IDM>,
        Vec<CompiledListSlot<S, V, DM, IDM>>,
    ) {
        if slots.len() == 1 {
            let Self {
                providers,
                compiled,
            } = slots.pop().unwrap();
            return (providers, vec![compiled]);
        }
        let mut providers = super::RuntimeModel::new(Vec::new()).into_providers();
        let mut handles = Vec::new();
        for Self {
            providers: slot,
            mut compiled,
        } in slots
        {
            compiled.declaration = providers.variables.len();
            compiled.policy = if compiled.dynamic_identity.is_some() {
                providers.lists.dynamic.len()
            } else {
                providers.lists.typed.len()
            };
            providers.variables.extend(slot.variables);
            providers.lists.typed.extend(slot.lists.typed);
            providers.lists.dynamic.extend(slot.lists.dynamic);
            handles.push(compiled);
        }
        (providers, handles)
    }
    pub(crate) fn access(&self) -> RuntimeListSlot<'_, S, V, DM, IDM> {
        self.compiled.bind(&self.providers)
    }
}
