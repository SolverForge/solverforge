//! Public static facade for canonical list ruin-and-recreate mechanics.

use crate::heuristic::r#move::list_kernel::StaticListRuinAccess;
use std::borrow::Cow;
use std::fmt::Debug;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;
use solverforge_scoring::ListField;

use super::list_kernel::{
    merged_ruin_sources, ruin_count, ruin_do_move, ruin_entity_indices, ruin_is_doable,
    ruin_left_lists_reversed, ruin_left_solution_unchanged, ruin_tabu_signature, ruin_undo_move,
    single_ruin_source, RecreateDestinations, RuinSources, RuinUndo,
};
use super::{Move, MoveTabuSignature};

/// A self-contained list ruin-and-recreate move.
///
/// Its public function-pointer constructor remains unchanged. Candidate
/// mutation, restore, undo, owner policy, precedence filtering, and tabu
/// mechanics live in `move::list_kernel` so runtime list moves reuse the same
/// implementation instead of translating through this facade.
pub(crate) struct ListRuinMove<S, V> {
    sources: RuinSources,
    entity_indices: SmallVec<[usize; 8]>,
    access: StaticListRuinAccess<S, V>,
    skip_empty_destinations: bool,
    destinations: RecreateDestinations,
}

impl<S, V: Debug> Debug for ListRuinMove<S, V> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ListRuinMove")
            .field("sources", &self.sources)
            .field("variable_name", &self.access.variable_name)
            .finish()
    }
}

impl<S, V> ListRuinMove<S, V> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        entity_index: usize,
        element_indices: &[usize],
        entity_count: fn(&S) -> usize,
        list_len: fn(&S, usize) -> usize,
        list_get: fn(&S, usize, usize) -> Option<V>,
        list_remove: fn(&mut S, usize, usize) -> V,
        list_insert: fn(&mut S, usize, usize, V),
        variable_name: &'static str,
        descriptor_index: usize,
    ) -> Self {
        Self::from_sources(
            single_ruin_source(entity_index, SmallVec::from_slice(element_indices)),
            entity_count,
            list_len,
            list_get,
            list_remove,
            list_insert,
            variable_name,
            descriptor_index,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_multi_source(
        sources: RuinSources,
        entity_count: fn(&S) -> usize,
        list_len: fn(&S, usize) -> usize,
        list_get: fn(&S, usize, usize) -> Option<V>,
        list_remove: fn(&mut S, usize, usize) -> V,
        list_insert: fn(&mut S, usize, usize, V),
        variable_name: &'static str,
        descriptor_index: usize,
    ) -> Self {
        Self::from_sources(
            merged_ruin_sources(sources),
            entity_count,
            list_len,
            list_get,
            list_remove,
            list_insert,
            variable_name,
            descriptor_index,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_sources(
        sources: RuinSources,
        entity_count: fn(&S) -> usize,
        list_len: fn(&S, usize) -> usize,
        list_get: fn(&S, usize, usize) -> Option<V>,
        list_remove: fn(&mut S, usize, usize) -> V,
        list_insert: fn(&mut S, usize, usize, V),
        variable_name: &'static str,
        descriptor_index: usize,
    ) -> Self {
        let entity_indices = ruin_entity_indices(&sources);
        Self {
            sources,
            entity_indices,
            access: StaticListRuinAccess {
                entity_count,
                list_len,
                list_get,
                list_remove,
                list_insert,
                element_owner_fn: None,
                precedence_element_count: None,
                precedence_index_to_element: None,
                precedence_successors_fn: None,
                variable_name,
                descriptor_index,
                list_field: None,
            },
            skip_empty_destinations: false,
            destinations: RecreateDestinations::ALL,
        }
    }

    /// Restricts recreate to the given owners, as a ruin emitted from a list
    /// with a distance meter does.
    #[cfg(test)]
    pub(crate) fn with_recreate_destinations(mut self, destinations: RecreateDestinations) -> Self {
        self.destinations = destinations;
        self
    }

    /// Sets how recreate reads an entity's planning list, so it can ask the
    /// score director how list edits to different entities couple.
    pub(crate) fn with_list_field(mut self, list_field: Option<ListField<S>>) -> Self {
        self.access.list_field = list_field;
        self
    }

    pub(crate) fn with_element_owner_fn(
        mut self,
        element_owner_fn: Option<fn(&S, &V) -> Option<usize>>,
    ) -> Self {
        self.access.element_owner_fn = element_owner_fn;
        self
    }

    pub(crate) fn with_precedence_hooks(
        mut self,
        element_count: Option<fn(&S) -> usize>,
        index_to_element: Option<fn(&S, usize) -> V>,
        successors_fn: Option<fn(&S, &V, &mut Vec<V>)>,
    ) -> Self {
        self.access.precedence_element_count = element_count;
        self.access.precedence_index_to_element = index_to_element;
        self.access.precedence_successors_fn = successors_fn;
        self
    }

    pub(crate) fn with_skip_empty_destinations(mut self, skip_empty_destinations: bool) -> Self {
        self.skip_empty_destinations = skip_empty_destinations;
        self
    }

    pub(crate) fn entity_index(&self) -> usize {
        self.sources.iter().next().map_or(0, |(entity, _)| entity)
    }

    pub(crate) fn element_indices(&self) -> &[usize] {
        self.sources
            .iter()
            .next()
            .map_or(&[], |(_, indices)| indices)
    }

    pub(crate) fn ruin_count(&self) -> usize {
        ruin_count(&self.sources)
    }
}

impl<S, V> Move<S> for ListRuinMove<S, V>
where
    S: PlanningSolution,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
{
    type Undo = RuinUndo;

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        ruin_is_doable(&self.access, &self.sources, score_director, &mut ())
    }

    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
        ruin_do_move(
            &self.access,
            &self.sources,
            self.skip_empty_destinations,
            &self.destinations,
            score_director,
        )
    }

    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
        ruin_undo_move(&self.access, &self.sources, &undo, score_director);
    }

    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        ruin_left_solution_unchanged(&self.sources, undo)
    }

    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
        ruin_left_lists_reversed(&self.access, &self.sources, undo, score_director)
    }

    fn descriptor_index(&self) -> usize {
        self.access.descriptor_index
    }

    fn entity_indices(&self) -> &[usize] {
        &self.entity_indices
    }

    fn variable_name(&self) -> &str {
        self.access.variable_name
    }

    fn telemetry_label(&self) -> &'static str {
        "list_ruin"
    }

    fn tabu_signature<D: Director<S>>(&self, score_director: &D) -> Cow<'_, MoveTabuSignature> {
        Cow::Owned(ruin_tabu_signature(
            &self.access,
            &self.sources,
            &self.entity_indices,
            score_director,
        ))
    }
}

#[cfg(test)]
pub(crate) fn final_positions_after_insertions(
    placements: &SmallVec<[(usize, usize); 8]>,
) -> SmallVec<[usize; 8]> {
    super::list_kernel::final_positions_after_insertions(placements)
}
