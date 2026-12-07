//! Ruin-and-recreate access over the compact runtime list carrier.

use std::fmt;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::ListField;

use crate::builder::context::list_access::ListAccess;
use crate::builder::context::RuntimeListElement;
use crate::heuristic::r#move::list_kernel::{ListChangeAccess, ListMoveAccess, ListRuinAccess};
use crate::heuristic::selector::precedence_route::{
    build_precedence_route_graph, PrecedenceRouteGraph,
};
use crate::list_placement::OwnerRestriction;

use super::{dynamic_element, static_element, static_element_ref, RuntimeListMoveAccess};

impl<S, V> ListRuinAccess<S> for RuntimeListMoveAccess<S, V>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    fn entity_count(&self, solution: &S) -> usize {
        self.entity_count(solution)
    }

    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> Self::Element {
        ListChangeAccess::list_remove(self, solution, entity, position)
            .expect("runtime list ruin source position must be valid")
    }

    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: Self::Element) {
        ListChangeAccess::list_insert(self, solution, entity, position, value);
    }

    fn has_owner_binding(&self) -> bool {
        self.ownership_policy().is_explicit()
    }

    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        element: &Self::Element,
    ) -> OwnerRestriction {
        if !self.has_owner_binding() {
            return OwnerRestriction::Unrestricted;
        }
        let owner = match self {
            Self::Static(access) => (access.element_owner.expect("explicit owner"))(
                solution,
                static_element_ref(element),
            ),
            Self::Dynamic { slot, .. } => {
                ListAccess::element_owner(slot, solution, &dynamic_element(element))
                    .expect("runtime list ruin owner access requires validated metadata")
            }
        };
        match owner {
            Some(owner) if owner < entity_count => OwnerRestriction::Fixed(owner),
            Some(_) => OwnerRestriction::Invalid,
            None => OwnerRestriction::Unrestricted,
        }
    }

    fn list_field(&self) -> Option<ListField<S>> {
        match self {
            Self::Static(access) => access.list_field,
            Self::Dynamic { .. } => None,
        }
    }

    fn recreate_precedence_graph(
        &self,
        solution: &S,
    ) -> Option<(Vec<Self::Element>, PrecedenceRouteGraph)> {
        if !self.precedence_policy().has_successors() {
            return None;
        }
        let elements = match self {
            Self::Static(access) => (0..(access.element_count)(solution))
                .map(|index| RuntimeListElement::Static((access.index_to_element)(solution, index)))
                .collect(),
            Self::Dynamic { slot, .. } => (0..ListAccess::element_count(slot, solution))
                .map(|index| {
                    ListAccess::index_to_element(slot, solution, index)
                        .map(RuntimeListElement::Dynamic)
                })
                .collect::<Option<Vec<_>>>()?,
        };
        let graph = build_precedence_route_graph(
            solution,
            &elements,
            |solution, element, successors| match self {
                Self::Static(access) => {
                    let mut values = Vec::new();
                    (access.precedence_successors.expect("validated successors"))(
                        solution,
                        static_element(element),
                        &mut values,
                    );
                    successors.extend(values.into_iter().map(RuntimeListElement::Static));
                }
                Self::Dynamic { slot, .. } => {
                    let mut values = Vec::new();
                    ListAccess::extend_precedence_successors(
                        slot,
                        solution,
                        dynamic_element(&element),
                        &mut values,
                    )
                    .expect("runtime list ruin precedence requires validated successors");
                    successors.extend(values.into_iter().map(RuntimeListElement::Dynamic));
                }
            },
            |solution| self.entity_count(solution),
            |solution, entity| ListMoveAccess::list_len(self, solution, entity),
            |solution, entity, position| ListMoveAccess::list_get(self, solution, entity, position),
        );
        Some((elements, graph))
    }
}
