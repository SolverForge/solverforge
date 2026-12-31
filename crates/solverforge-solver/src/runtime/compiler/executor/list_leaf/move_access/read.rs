//! Dispatch only the physical read, not the whole signature or trace builder.
//! Mutation still uses the concrete slot so transferred elements stay untagged.

use std::fmt;

use solverforge_core::domain::PlanningSolution;

use super::{ListMoveAccess, ListRangeAccess, MoveAccessRef, RuntimeListMoveAccess};
use crate::heuristic::r#move::metadata::{
    encode_option_debug, encode_runtime_dynamic_list_source, NONE_ID,
};

#[derive(Debug, PartialEq)]
pub(crate) enum ReadValue<V> {
    Static(V),
    Generated(usize),
    Dynamic(usize),
}

impl<S, V, DM, IDM> ListMoveAccess<S> for RuntimeListMoveAccess<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    type Element = ReadValue<V>;

    fn descriptor_index(&self) -> usize {
        self.descriptor_index()
    }
    fn variable_name(&self) -> &'static str {
        self.variable_name()
    }

    fn list_len(&self, solution: &S, entity: usize) -> usize {
        match self.view() {
            MoveAccessRef::Static(a) => ListMoveAccess::list_len(a, solution, entity),
            MoveAccessRef::Generated(a) => ListMoveAccess::list_len(a, solution, entity),
            MoveAccessRef::Dynamic(a) => ListMoveAccess::list_len(&a, solution, entity),
        }
    }

    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<Self::Element> {
        match self.view() {
            MoveAccessRef::Static(a) => {
                ListMoveAccess::list_get(a, solution, entity, position).map(ReadValue::Static)
            }
            MoveAccessRef::Generated(a) => {
                ListMoveAccess::list_get(a, solution, entity, position).map(ReadValue::Generated)
            }
            MoveAccessRef::Dynamic(a) => {
                ListMoveAccess::list_get(&a, solution, entity, position).map(ReadValue::Dynamic)
            }
        }
    }

    fn tabu_value_id(&self, _: &S, value: Option<&Self::Element>) -> u64 {
        match value {
            Some(ReadValue::Static(v)) => encode_option_debug(Some(v)),
            Some(ReadValue::Generated(v)) => encode_option_debug(Some(v)),
            Some(ReadValue::Dynamic(key)) => encode_runtime_dynamic_list_source(*key),
            None => NONE_ID,
        }
    }
}

impl<S, V, DM, IDM> ListRangeAccess<S> for RuntimeListMoveAccess<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    type Element = ReadValue<V>;

    fn descriptor_index(&self) -> usize {
        self.descriptor_index()
    }
    fn variable_name(&self) -> &'static str {
        self.variable_name()
    }
    fn list_len(&self, solution: &S, entity: usize) -> usize {
        ListMoveAccess::list_len(self, solution, entity)
    }
    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<Self::Element> {
        ListMoveAccess::list_get(self, solution, entity, position)
    }
    fn tabu_value_id(&self, solution: &S, value: Option<&Self::Element>) -> u64 {
        ListMoveAccess::tabu_value_id(self, solution, value)
    }
}
