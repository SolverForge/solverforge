//! Direct field access for macro-generated list moves.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::ListField;

use crate::builder::context::list::GeneratedListHooks;
use crate::builder::context::list_access::ListAccessError;
use crate::heuristic::r#move::list_kernel::{
    ListChangeAccess, ListMoveAccess, ListRangeAccess, ListReverseAccess, ListRuinAccess,
    ListSwapAccess, ListWindowAccess,
};
use crate::heuristic::selector::precedence_route::{
    build_precedence_route_graph, PrecedenceRouteGraph,
};
use crate::list_placement::OwnerRestriction;

pub(crate) struct GeneratedListMoveAccess<S> {
    pub(super) descriptor: usize,
    pub(super) name: &'static str,
    pub(super) hooks: GeneratedListHooks<S>,
    pub(super) element_count: fn(&S) -> usize,
    pub(super) list_field: Option<ListField<S>>,
}

impl<S: PlanningSolution> ListMoveAccess<S> for GeneratedListMoveAccess<S> {
    type Element = usize;

    fn descriptor_index(&self) -> usize {
        self.descriptor
    }

    fn variable_name(&self) -> &'static str {
        self.name
    }

    fn list_len(&self, solution: &S, entity: usize) -> usize {
        solution
            .generated_list(self.descriptor, entity)
            .map_or(0, <[usize]>::len)
    }

    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<usize> {
        solution
            .generated_list(self.descriptor, entity)?
            .get(position)
            .copied()
    }
}

impl<S: PlanningSolution> ListRangeAccess<S> for GeneratedListMoveAccess<S> {
    type Element = usize;

    fn descriptor_index(&self) -> usize {
        self.descriptor
    }

    fn variable_name(&self) -> &'static str {
        self.name
    }

    fn list_len(&self, solution: &S, entity: usize) -> usize {
        ListMoveAccess::list_len(self, solution, entity)
    }

    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<usize> {
        ListMoveAccess::list_get(self, solution, entity, position)
    }
}

impl<S: PlanningSolution> ListChangeAccess<S> for GeneratedListMoveAccess<S> {
    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> Option<usize> {
        Some(
            solution
                .generated_list_mut(self.descriptor, entity)?
                .remove(position),
        )
    }

    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: usize) {
        if let Some(list) = solution.generated_list_mut(self.descriptor, entity) {
            list.insert(position, value);
        }
    }
}

impl<S: PlanningSolution> ListSwapAccess<S> for GeneratedListMoveAccess<S> {
    fn list_set(
        &self,
        solution: &mut S,
        entity: usize,
        position: usize,
        value: usize,
    ) -> Result<(), ListAccessError> {
        if let Some(slot) = solution
            .generated_list_mut(self.descriptor, entity)
            .and_then(|list| list.get_mut(position))
        {
            *slot = value;
        }
        Ok(())
    }
}

impl<S: PlanningSolution> ListReverseAccess<S> for GeneratedListMoveAccess<S> {
    fn list_reverse(
        &self,
        solution: &mut S,
        entity: usize,
        start: usize,
        end: usize,
    ) -> Result<(), ListAccessError> {
        if let Some(list) = solution.generated_list_mut(self.descriptor, entity) {
            list[start..end].reverse();
        }
        Ok(())
    }
}

impl<S: PlanningSolution> ListWindowAccess<S> for GeneratedListMoveAccess<S> {
    fn sublist_remove(
        &self,
        solution: &mut S,
        entity: usize,
        start: usize,
        end: usize,
    ) -> Result<Vec<usize>, ListAccessError> {
        Ok(solution
            .generated_list_mut(self.descriptor, entity)
            .map(|list| list.drain(start..end).collect())
            .unwrap_or_default())
    }

    fn sublist_insert(
        &self,
        solution: &mut S,
        entity: usize,
        position: usize,
        values: Vec<usize>,
    ) -> Result<(), ListAccessError> {
        if let Some(list) = solution.generated_list_mut(self.descriptor, entity) {
            list.splice(position..position, values);
        }
        Ok(())
    }
}

impl<S: PlanningSolution> ListRuinAccess<S> for GeneratedListMoveAccess<S> {
    fn entity_count(&self, solution: &S) -> usize {
        solution.generated_list_owner_count(self.descriptor)
    }

    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> usize {
        ListChangeAccess::list_remove(self, solution, entity, position)
            .expect("generated ruin source must address an existing list")
    }

    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: usize) {
        ListChangeAccess::list_insert(self, solution, entity, position, value);
    }

    fn has_owner_binding(&self) -> bool {
        self.hooks.owner.is_some()
    }

    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        element: &usize,
    ) -> OwnerRestriction {
        OwnerRestriction::from_hook_owner(
            self.hooks.owner.and_then(|owner| owner(solution, element)),
            entity_count,
        )
    }

    fn list_field(&self) -> Option<ListField<S>> {
        self.list_field
    }

    fn recreate_precedence_graph(
        &self,
        solution: &S,
    ) -> Option<(Vec<usize>, PrecedenceRouteGraph)> {
        let successors = self.hooks.successors?;
        let elements: Vec<_> = (0..(self.element_count)(solution))
            .map(|index| (self.hooks.index_to_element)(solution, index))
            .collect();
        let graph = build_precedence_route_graph(
            solution,
            &elements,
            successors,
            |solution| solution.generated_list_owner_count(self.descriptor),
            |solution, entity| ListMoveAccess::list_len(self, solution, entity),
            |solution, entity, position| ListMoveAccess::list_get(self, solution, entity, position),
        );
        Some((elements, graph))
    }
}
