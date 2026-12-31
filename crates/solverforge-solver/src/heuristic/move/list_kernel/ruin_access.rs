//! Access boundary for shared list ruin-and-recreate mechanics.

#[cfg(test)]
use crate::list_placement::owner_restriction;
use std::fmt;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::ListField;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::precedence_route::{observed_route_graph, RecreateGraph};
use crate::list_placement::OwnerRestriction;
use crate::stats::choice::Observe;

use super::ListMoveAccess;

/// Native lists can slide an insertion one place with a two-element reversal.
/// Host ruin slots only promise insertion and removal, not range mutation.
pub(crate) trait TrialAdvance<S, const NATIVE: bool>: ListRuinAccess<S> {
    fn advance(&self, solution: &mut S, owner: usize, position: usize) {
        let element = self.list_remove(solution, owner, position);
        self.list_insert(solution, owner, position + 1, element);
    }
}

impl<S, A: ListRuinAccess<S> + super::ListReverseAccess<S>> TrialAdvance<S, true> for A {
    fn advance(&self, solution: &mut S, owner: usize, position: usize) {
        self.list_reverse(solution, owner, position, position + 2)
            .expect("adjacent positions in a native insertion sweep");
    }
}

/// Physical list operations and optional metadata consumed by ruin/recreate.
///
/// The static facade keeps its function-pointer contract in
/// [`StaticListRuinAccess`]. A future runtime carrier implements this trait
/// directly over `RuntimeListSlot`; the algorithm never needs a static
/// selector fallback or an erased element representation.
pub(crate) trait ListRuinAccess<S>: ListMoveAccess<S> {
    fn entity_count(&self, solution: &S) -> usize;
    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> Self::Element;
    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: Self::Element);
    fn has_owner_binding(&self) -> bool;
    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        element: &Self::Element,
    ) -> OwnerRestriction;
    /// Absent metadata is not an interrupted build: the latter must abort repair.
    fn recreate_precedence_graph(
        &self,
        solution: &S,
        work: &mut impl Observe,
    ) -> Result<RecreateGraph<Self::Element>, ()>;

    fn build_recreate_graph(
        &self,
        solution: &S,
        count: usize,
        element_at: impl Fn(usize) -> Option<Self::Element>,
        successors: impl FnMut(&S, &Self::Element, &mut Vec<Self::Element>),
        work: &mut impl Observe,
    ) -> Result<RecreateGraph<Self::Element>, ()> {
        let mut elements = Vec::with_capacity(count);
        for index in 0..count {
            if work.stopped() {
                return Err(());
            }
            let Some(element) = element_at(index) else {
                return Ok(None);
            };
            elements.push(element);
        }
        let graph = observed_route_graph(
            solution,
            &elements,
            successors,
            self.entity_count(solution),
            |owner| self.list_len(solution, owner),
            |owner, pos| self.list_get(solution, owner, pos),
            work,
        )
        .ok_or(())?;
        Ok(Some((elements, graph)))
    }

    /// Reads an entity's planning list, so recreate can ask the score
    /// director how list edits to different entities couple; `None` when the
    /// lists are not `Vec<usize>` fields of the model.
    fn list_field(&self) -> Option<ListField<S>>;
}

#[cfg(test)]
/// Static function-pointer access retained by the public `ListRuinMove`.
pub(crate) struct StaticListRuinAccess<S, V> {
    pub(crate) entity_count: fn(&S) -> usize,
    pub(crate) list_len: fn(&S, usize) -> usize,
    pub(crate) list_get: fn(&S, usize, usize) -> Option<V>,
    pub(crate) list_remove: fn(&mut S, usize, usize) -> V,
    pub(crate) list_insert: fn(&mut S, usize, usize, V),
    pub(crate) element_owner_fn: Option<fn(&S, &V) -> Option<usize>>,
    pub(crate) precedence_element_count: Option<fn(&S) -> usize>,
    pub(crate) precedence_index_to_element: Option<fn(&S, usize) -> V>,
    pub(crate) precedence_successors_fn: Option<fn(&S, &V, &mut Vec<V>)>,
    pub(crate) variable_name: &'static str,
    pub(crate) descriptor_index: usize,
    pub(crate) list_field: Option<ListField<S>>,
}

#[cfg(test)]
impl<S, V> TrialAdvance<S, false> for StaticListRuinAccess<S, V> where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static
{
}

#[cfg(test)]
impl<S, V> Copy for StaticListRuinAccess<S, V> {}

#[cfg(test)]
impl<S, V> Clone for StaticListRuinAccess<S, V> {
    fn clone(&self) -> Self {
        *self
    }
}

#[cfg(test)]
impl<S, V> fmt::Debug for StaticListRuinAccess<S, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StaticListRuinAccess")
            .field("variable_name", &self.variable_name)
            .field("descriptor_index", &self.descriptor_index)
            .field("has_element_owner", &self.element_owner_fn.is_some())
            .field(
                "has_precedence_successors",
                &self.precedence_successors_fn.is_some(),
            )
            .finish()
    }
}

#[cfg(test)]
impl<S, V> ListMoveAccess<S> for StaticListRuinAccess<S, V>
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

    fn list_get(&self, solution: &S, entity: usize, position: usize) -> Option<Self::Element> {
        (self.list_get)(solution, entity, position)
    }
}

#[cfg(test)]
impl<S, V> ListRuinAccess<S> for StaticListRuinAccess<S, V>
where
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    fn entity_count(&self, solution: &S) -> usize {
        (self.entity_count)(solution)
    }

    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> Self::Element {
        (self.list_remove)(solution, entity, position)
    }

    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: Self::Element) {
        (self.list_insert)(solution, entity, position, value);
    }

    fn has_owner_binding(&self) -> bool {
        self.element_owner_fn.is_some()
    }

    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        element: &Self::Element,
    ) -> OwnerRestriction {
        owner_restriction(self.element_owner_fn, solution, entity_count, element)
    }

    fn list_field(&self) -> Option<ListField<S>> {
        self.list_field
    }

    fn recreate_precedence_graph(
        &self,
        solution: &S,
        work: &mut impl Observe,
    ) -> Result<RecreateGraph<Self::Element>, ()> {
        let (Some(count), Some(element_at), Some(successors)) = (
            self.precedence_element_count,
            self.precedence_index_to_element,
            self.precedence_successors_fn,
        ) else {
            return Ok(None);
        };
        self.build_recreate_graph(
            solution,
            count(solution),
            |index| Some(element_at(solution, index)),
            successors,
            work,
        )
    }
}

/// Runtime list access reuses the same ruin/recreate mechanics as the static
/// public facade. Ownership is explicit only when the compiled slot declared
/// it; successors-only precedence remains sufficient for recreate pruning.
impl<S, V, DM, IDM> ListRuinAccess<S> for RuntimeListSlot<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn entity_count(&self, solution: &S) -> usize {
        ListAccess::entity_count(self, solution)
    }

    fn list_remove(&self, solution: &mut S, entity: usize, position: usize) -> Self::Element {
        ListAccess::list_remove(self, solution, entity, position)
            .expect("runtime list ruin source position must be valid")
    }

    fn list_insert(&self, solution: &mut S, entity: usize, position: usize, value: Self::Element) {
        ListAccess::list_insert(self, solution, entity, position, value);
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
        match ListAccess::element_owner(self, solution, element)
            .expect("runtime list ruin owner access requires validated explicit metadata")
        {
            Some(owner) if owner < entity_count => OwnerRestriction::Fixed(owner),
            Some(_) => OwnerRestriction::Invalid,
            None => OwnerRestriction::Unrestricted,
        }
    }

    fn list_field(&self) -> Option<ListField<S>> {
        match self {
            RuntimeListSlot::Static { slot, .. } => slot.list_field,
            RuntimeListSlot::Dynamic(_) => None,
        }
    }

    fn recreate_precedence_graph(
        &self,
        solution: &S,
        work: &mut impl Observe,
    ) -> Result<RecreateGraph<Self::Element>, ()> {
        if !self.precedence_policy().has_successors() {
            return Ok(None);
        }
        let slot = self;
        self.build_recreate_graph(
            solution,
            ListAccess::element_count(slot, solution),
            |index| ListAccess::index_to_element(slot, solution, index),
            |solution, element, successors| {
                ListAccess::extend_precedence_successors(slot, solution, element, successors)
                    .expect("runtime list ruin requires validated successors");
            },
            work,
        )
    }
}
