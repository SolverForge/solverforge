//! Each frozen slot owns its cursor data and compact static mutation hooks.
//! Recipes borrow the compact hooks. Dynamic moves use the original
//! slot directly, including its resolved ownership and precedence policies.

mod generated;
mod read;
mod ruin;

use generated::GeneratedListMoveAccess;

pub(super) use ruin::DynamicRuinAccess;

use std::fmt;

use solverforge_scoring::ListField;

use crate::builder::context::list_access::ListAccessError;
use crate::builder::context::RuntimeListSlot;
use crate::heuristic::r#move::list_kernel::{
    ListChangeAccess, ListMoveAccess, ListRangeAccess, ListReverseAccess, ListSwapAccess,
    ListWindowAccess,
};

pub(crate) enum ListMoveHooks<S, V> {
    Static(StaticRuntimeListMoveAccess<S, V>),
    Generated(GeneratedListMoveAccess<S>),
}
pub(super) enum MoveAccessRef<'a, S, V> {
    Static(&'a StaticRuntimeListMoveAccess<S, V>),
    Generated(&'a GeneratedListMoveAccess<S>),
    Dynamic(DynamicRuinAccess<'a, S>),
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

impl<S, V> ListMoveHooks<S, V> {
    pub(crate) fn new<DM, IDM>(slot: &crate::builder::ListVariableSlot<S, V, DM, IDM>) -> Self {
        if let Some(hooks) = slot.generated {
            ListMoveHooks::Generated(GeneratedListMoveAccess {
                descriptor: slot.descriptor_index,
                name: slot.variable_name,
                hooks: hooks(slot),
                element_count: slot.element_count,
                list_field: slot.list_field,
            })
        } else {
            ListMoveHooks::Static(StaticRuntimeListMoveAccess {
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
            })
        }
    }
}
/// Recipes retain only references into frozen resources, never cursor scratch.
pub(crate) enum RuntimeListMoveAccess<'a, S, V, DM, IDM> {
    Native(
        &'a ListMoveHooks<S, V>,
        std::marker::PhantomData<fn() -> (DM, IDM)>,
    ),
    Dynamic(crate::builder::context::RuntimeDynamicListSlot<'a, S>),
}
impl<'a, S, V, DM, IDM> RuntimeListSlot<'a, S, V, DM, IDM> {
    pub(super) fn move_access(&self) -> RuntimeListMoveAccess<'a, S, V, DM, IDM> {
        match self {
            Self::Static { hooks, .. } => {
                RuntimeListMoveAccess::Native(hooks, std::marker::PhantomData)
            }
            Self::Dynamic(slot) => RuntimeListMoveAccess::Dynamic(*slot),
        }
    }
}
impl<'a, S, V, DM, IDM> RuntimeListMoveAccess<'a, S, V, DM, IDM> {
    pub(super) fn view(&self) -> MoveAccessRef<'a, S, V> {
        match self {
            Self::Native(ListMoveHooks::Static(access), _) => MoveAccessRef::Static(access),
            Self::Native(ListMoveHooks::Generated(access), _) => MoveAccessRef::Generated(access),
            Self::Dynamic(slot) => MoveAccessRef::Dynamic(DynamicRuinAccess {
                slot: slot.slot,
                ownership: slot.policies.ownership_policy(),
                precedence: slot.policies.precedence_policy(),
            }),
        }
    }
}
impl<S, V, DM, IDM> fmt::Debug for RuntimeListMoveAccess<'_, S, V, DM, IDM> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.view() {
            MoveAccessRef::Generated(access) => formatter
                .debug_struct("RuntimeListMoveAccess::Generated")
                .field("variable_name", &access.name)
                .field("descriptor_index", &access.descriptor)
                .finish(),
            MoveAccessRef::Static(access) => formatter
                .debug_struct("RuntimeListMoveAccess::Static")
                .field("entity_type_name", &access.entity_type_name)
                .field("variable_name", &access.variable_name)
                .field("descriptor_index", &access.descriptor_index)
                .finish(),
            MoveAccessRef::Dynamic(DynamicRuinAccess { slot, .. }) => formatter
                .debug_tuple("RuntimeListMoveAccess::Dynamic")
                .field(slot)
                .finish(),
        }
    }
}

impl<S, V, DM, IDM> RuntimeListMoveAccess<'_, S, V, DM, IDM> {
    pub(super) fn descriptor_index(&self) -> usize {
        match self.view() {
            MoveAccessRef::Static(access) => access.descriptor_index,
            MoveAccessRef::Generated(access) => access.descriptor,
            MoveAccessRef::Dynamic(DynamicRuinAccess { slot, .. }) => slot.descriptor_index(),
        }
    }

    pub(super) fn variable_name(&self) -> &'static str {
        match self.view() {
            MoveAccessRef::Static(access) => access.variable_name,
            MoveAccessRef::Generated(access) => access.name,
            MoveAccessRef::Dynamic(access) => access.slot.variable_name,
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
