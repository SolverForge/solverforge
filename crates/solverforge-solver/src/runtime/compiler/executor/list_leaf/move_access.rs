//! Compact list access retained by emitted runtime moves.
//!
//! Cursor generation keeps the complete compiled slot, including distance
//! meters and construction metadata. Emitted moves need only mutation,
//! identity, tabu, ownership, and ruin-recreate access. The frozen selector
//! builds one meter-free carrier per slot; its candidates borrow that carrier.

mod generated;
mod ruin;

use generated::GeneratedListMoveAccess;

pub(super) use ruin::DynamicRuinAccess;

use std::fmt;

use solverforge_core::domain::DynamicListVariableSlot;
use solverforge_scoring::ListField;

use crate::builder::context::list_access::{ListAccess, ListAccessError};
use crate::builder::context::{OwnershipPolicy, PrecedencePolicy, RuntimeListSlot};
use crate::heuristic::r#move::list_kernel::{
    ListChangeAccess, ListMoveAccess, ListRangeAccess, ListReverseAccess, ListSwapAccess,
    ListWindowAccess,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

pub(crate) enum RuntimeListMoveAccess<S, V> {
    Static(StaticRuntimeListMoveAccess<S, V>),
    Generated(GeneratedListMoveAccess<S>),
    Dynamic {
        slot: DynamicListVariableSlot<S>,
        ownership_policy: OwnershipPolicy,
        precedence_policy: PrecedencePolicy,
        variable_name: &'static str,
    },
}

pub(crate) struct StaticRuntimeListMoveAccess<S, V> {
    entity_type_name: &'static str,
    variable_name: &'static str,
    descriptor_index: usize,
    entity_count: fn(&S) -> usize,
    element_count: fn(&S) -> usize,
    index_to_element: fn(&S, usize) -> V,
    list_len: fn(&S, usize) -> usize,
    list_get: fn(&S, usize, usize) -> Option<V>,
    list_remove: fn(&mut S, usize, usize) -> Option<V>,
    list_insert: fn(&mut S, usize, usize, V),
    list_set: fn(&mut S, usize, usize, V),
    list_reverse: fn(&mut S, usize, usize, usize),
    sublist_remove: fn(&mut S, usize, usize, usize) -> Vec<V>,
    sublist_insert: fn(&mut S, usize, usize, Vec<V>),
    element_owner: Option<fn(&S, &V) -> Option<usize>>,
    precedence_successors: Option<fn(&S, &V, &mut Vec<V>)>,
    list_field: Option<ListField<S>>,
}

impl<S, V> Copy for StaticRuntimeListMoveAccess<S, V> {}

impl<S, V> Clone for StaticRuntimeListMoveAccess<S, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, V> RuntimeListMoveAccess<S, V> {
    pub(super) fn from_slot<DM, IDM>(slot: &RuntimeListSlot<S, V, DM, IDM>) -> Self
    where
        S: Clone + Send + Sync + 'static,
        V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
        DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
        IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    {
        match slot {
            RuntimeListSlot::Static { slot, .. } if slot.generated.is_some() => {
                let hooks = slot.generated.expect("generated slot reads its hooks");
                Self::Generated(GeneratedListMoveAccess {
                    descriptor: slot.descriptor_index,
                    name: slot.variable_name,
                    hooks: hooks(slot),
                    element_count: slot.element_count,
                    list_field: slot.list_field,
                })
            }
            RuntimeListSlot::Static { slot, .. } => Self::Static(StaticRuntimeListMoveAccess {
                entity_type_name: slot.entity_type_name,
                variable_name: slot.variable_name,
                descriptor_index: slot.descriptor_index,
                entity_count: slot.entity_count,
                element_count: slot.element_count,
                index_to_element: slot.index_to_element,
                list_len: slot.list_len,
                list_get: slot.list_get,
                list_remove: slot.list_remove,
                list_insert: slot.list_insert,
                list_set: slot.list_set,
                list_reverse: slot.list_reverse,
                sublist_remove: slot.sublist_remove,
                sublist_insert: slot.sublist_insert,
                element_owner: slot.element_owner_fn,
                precedence_successors: slot.precedence_successors_fn(),
                list_field: slot.list_field,
            }),
            RuntimeListSlot::Dynamic(dynamic) => Self::Dynamic {
                slot: (**dynamic).clone(),
                ownership_policy: slot.ownership_policy(),
                precedence_policy: slot.precedence_policy(),
                variable_name: ListAccess::variable_name(slot),
            },
        }
    }
}

impl<S, V> fmt::Debug for RuntimeListMoveAccess<S, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Generated(access) => formatter
                .debug_struct("RuntimeListMoveAccess::Generated")
                .field("variable_name", &access.name)
                .field("descriptor_index", &access.descriptor)
                .finish(),
            Self::Static(access) => formatter
                .debug_struct("RuntimeListMoveAccess::Static")
                .field("entity_type_name", &access.entity_type_name)
                .field("variable_name", &access.variable_name)
                .field("descriptor_index", &access.descriptor_index)
                .finish(),
            Self::Dynamic { slot, .. } => formatter
                .debug_tuple("RuntimeListMoveAccess::Dynamic")
                .field(slot)
                .finish(),
        }
    }
}

impl<S, V> RuntimeListMoveAccess<S, V> {
    pub(super) fn descriptor_index(&self) -> usize {
        match self {
            Self::Static(access) => access.descriptor_index,
            Self::Generated(access) => access.descriptor,
            Self::Dynamic { slot, .. } => slot.descriptor_index(),
        }
    }

    pub(super) fn variable_name(&self) -> &'static str {
        match self {
            Self::Static(access) => access.variable_name,
            Self::Generated(access) => access.name,
            Self::Dynamic { variable_name, .. } => variable_name,
        }
    }
}

impl<S, V> ListMoveAccess<S> for StaticRuntimeListMoveAccess<S, V>
where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    type Element = V;

    fn descriptor_index(&self) -> usize {
        self.descriptor_index
    }

    fn variable_name(&self) -> &'static str {
        self.variable_name
    }

    fn list_len(&self, solution: &S, entity: usize) -> usize {
        (self.list_len)(solution, entity)
    }

    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<V> {
        (self.list_get)(solution, entity, position)
    }
}

impl<S, V> ListChangeAccess<S> for StaticRuntimeListMoveAccess<S, V>
where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> Option<V> {
        (self.list_remove)(solution, entity, position)
    }

    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: V) {
        (self.list_insert)(solution, entity, position, value);
    }
}

impl<S, V> ListSwapAccess<S> for StaticRuntimeListMoveAccess<S, V>
where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    fn list_set(
        &self,
        solution: &mut S,
        entity: usize,
        position: usize,
        value: V,
    ) -> Result<(), ListAccessError> {
        (self.list_set)(solution, entity, position, value);
        Ok(())
    }
}

impl<S, V> ListRangeAccess<S> for StaticRuntimeListMoveAccess<S, V>
where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    type Element = V;

    fn descriptor_index(&self) -> usize {
        self.descriptor_index
    }

    fn variable_name(&self) -> &'static str {
        self.variable_name
    }

    fn list_len(&self, solution: &S, entity: usize) -> usize {
        (self.list_len)(solution, entity)
    }

    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<V> {
        (self.list_get)(solution, entity, position)
    }
}

impl<S, V> ListReverseAccess<S> for StaticRuntimeListMoveAccess<S, V>
where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    fn list_reverse(
        &self,
        solution: &mut S,
        entity: usize,
        start: usize,
        end: usize,
    ) -> Result<(), ListAccessError> {
        (self.list_reverse)(solution, entity, start, end);
        Ok(())
    }
}

impl<S, V> ListWindowAccess<S> for StaticRuntimeListMoveAccess<S, V>
where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    fn sublist_remove(
        &self,
        solution: &mut S,
        entity: usize,
        start: usize,
        end: usize,
    ) -> Result<Vec<V>, ListAccessError> {
        Ok((self.sublist_remove)(solution, entity, start, end))
    }

    fn sublist_insert(
        &self,
        solution: &mut S,
        entity: usize,
        position: usize,
        values: Vec<V>,
    ) -> Result<(), ListAccessError> {
        (self.sublist_insert)(solution, entity, position, values);
        Ok(())
    }
}
