//! Ruin-and-recreate access over the compact runtime list carrier.

use std::fmt;

use solverforge_core::domain::{DynamicListVariableSlot, PlanningSolution};
use solverforge_scoring::ListField;

use crate::builder::context::list_access::ListAccess;
use crate::builder::context::{OwnershipPolicy, PrecedencePolicy};
use crate::heuristic::r#move::list_kernel::{
    ListChangeAccess, ListMoveAccess, ListRangeAccess, ListRuinAccess,
};
use crate::heuristic::r#move::metadata::{encode_runtime_dynamic_list_source, NONE_ID};
use crate::heuristic::selector::precedence_route::{
    build_precedence_route_graph, PrecedenceRouteGraph,
};
use crate::list_placement::OwnerRestriction;

use super::StaticRuntimeListMoveAccess;

impl<S, V> ListRuinAccess<S> for StaticRuntimeListMoveAccess<S, V>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    fn entity_count(&self, solution: &S) -> usize {
        (self.entity_count)(solution)
    }

    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> V {
        ListChangeAccess::list_remove(self, solution, entity, position)
            .expect("runtime list ruin source position must be valid")
    }

    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: V) {
        ListChangeAccess::list_insert(self, solution, entity, position, value);
    }

    fn has_owner_binding(&self) -> bool {
        self.element_owner.is_some()
    }

    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        element: &V,
    ) -> OwnerRestriction {
        let owner = self
            .element_owner
            .and_then(|owner| owner(solution, element));
        OwnerRestriction::from_hook_owner(owner, entity_count)
    }

    fn list_field(&self) -> Option<ListField<S>> {
        self.list_field
    }

    fn recreate_precedence_graph(&self, solution: &S) -> Option<(Vec<V>, PrecedenceRouteGraph)> {
        let successors = self.precedence_successors?;
        let elements: Vec<_> = (0..(self.element_count)(solution))
            .map(|index| (self.index_to_element)(solution, index))
            .collect();
        let graph = build_precedence_route_graph(
            solution,
            &elements,
            successors,
            self.entity_count,
            self.list_len,
            self.list_get,
        );
        Some((elements, graph))
    }
}

pub(in super::super) struct DynamicRuinAccess<'a, S> {
    pub(in super::super) slot: &'a DynamicListVariableSlot<S>,
    pub(in super::super) ownership: OwnershipPolicy,
    pub(in super::super) precedence: PrecedencePolicy,
}

impl<S: Clone + Send + Sync + 'static> ListMoveAccess<S> for DynamicRuinAccess<'_, S> {
    type Element = usize;

    fn descriptor_index(&self) -> usize {
        ListAccess::descriptor_index(self.slot)
    }
    fn variable_name(&self) -> &'static str {
        ListAccess::variable_name(self.slot)
    }
    fn list_len(&self, solution: &S, entity: usize) -> usize {
        ListAccess::list_len(self.slot, solution, entity)
    }
    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<usize> {
        ListAccess::list_get(self.slot, solution, entity, position)
    }

    fn tabu_value_id(&self, _: &S, value: Option<&usize>) -> u64 {
        value
            .copied()
            .map_or(NONE_ID, encode_runtime_dynamic_list_source)
    }
}

impl<S: Clone + Send + Sync + 'static> ListRangeAccess<S> for DynamicRuinAccess<'_, S> {
    type Element = usize;

    fn descriptor_index(&self) -> usize {
        ListMoveAccess::descriptor_index(self)
    }
    fn variable_name(&self) -> &'static str {
        ListMoveAccess::variable_name(self)
    }
    fn list_len(&self, solution: &S, entity: usize) -> usize {
        ListMoveAccess::list_len(self, solution, entity)
    }
    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<usize> {
        ListMoveAccess::list_get(self, solution, entity, position)
    }
    fn tabu_value_id(&self, solution: &S, value: Option<&usize>) -> u64 {
        ListMoveAccess::tabu_value_id(self, solution, value)
    }
}
impl<S: PlanningSolution + Clone + Send + Sync + 'static> ListRuinAccess<S>
    for DynamicRuinAccess<'_, S>
{
    fn entity_count(&self, solution: &S) -> usize {
        ListAccess::entity_count(self.slot, solution)
    }
    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> usize {
        ListAccess::list_remove(self.slot, solution, entity, position)
            .expect("runtime list ruin source position must be valid")
    }
    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: usize) {
        ListAccess::list_insert(self.slot, solution, entity, position, value);
    }
    fn has_owner_binding(&self) -> bool {
        self.ownership.is_explicit()
    }
    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        element: &usize,
    ) -> OwnerRestriction {
        let owner = if self.has_owner_binding() {
            ListAccess::element_owner(self.slot, solution, element)
                .expect("runtime list ruin owner access requires validated metadata")
        } else {
            None
        };
        OwnerRestriction::from_hook_owner(owner, entity_count)
    }
    fn list_field(&self) -> Option<ListField<S>> {
        None
    }
    fn recreate_precedence_graph(
        &self,
        solution: &S,
    ) -> Option<(Vec<usize>, PrecedenceRouteGraph)> {
        if !self.precedence.has_successors() {
            return None;
        }
        let slot = self.slot;
        let elements = (0..ListAccess::element_count(slot, solution))
            .map(|index| ListAccess::index_to_element(slot, solution, index))
            .collect::<Option<Vec<_>>>()?;
        let graph = build_precedence_route_graph(
            solution,
            &elements,
            |solution, element, successors| {
                ListAccess::extend_precedence_successors(slot, solution, element, successors)
                    .expect("runtime list ruin precedence requires validated successors");
            },
            |solution| ListAccess::entity_count(slot, solution),
            |solution, entity| ListAccess::list_len(slot, solution, entity),
            |solution, entity, position| ListAccess::list_get(slot, solution, entity, position),
        );
        Some((elements, graph))
    }
}
