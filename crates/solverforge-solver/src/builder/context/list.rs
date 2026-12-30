use std::fmt;
use std::marker::PhantomData;

use solverforge_scoring::ListField;

#[cfg(test)]
/// Canonical source key for the built-in `usize` planning-list representation.
/// Generated list models and dynamic bridge lists use their logical element ID
/// as the stable key; the per-run runtime binder maps it to source order.
pub(crate) fn usize_element_source_key<S>(_solution: &S, element: &usize) -> usize {
    *element
}

/// Function-pointer access to one list planning variable of a typed model.
///
/// `S` is the solution, `V` the list element type, and `DM` / `IDM` the
/// cross-entity and intra-entity distance meters nearby list selectors use.
/// Entity arguments are indexes into the owning entity collection and
/// positions are indexes into that entity's list. Generated models build
/// this through `planning_model!`.
pub struct ListVariableSlot<S, V, DM, IDM> {
    /// Type name of the entity that owns the list.
    pub entity_type_name: &'static str,
    /// Number of elements the lists draw from.
    pub element_count: fn(&S) -> usize,
    /// Every element currently assigned to some entity's list.
    pub assigned_elements: fn(&S) -> Vec<V>,
    /// Length of entity `entity`'s list.
    pub list_len: fn(&S, usize) -> usize,
    /// Removes and returns the element at `(entity, position)`; `None` when the
    /// entity does not exist.
    pub list_remove: fn(&mut S, usize, usize) -> Option<V>,
    /// Inserts an element at `(entity, position)`.
    pub list_insert: fn(&mut S, usize, usize, V),
    /// The element at `(entity, position)`, if any.
    pub list_get: fn(&S, usize, usize) -> Option<V>,
    /// Replaces the element at `(entity, position)`.
    pub list_set: fn(&mut S, usize, usize, V),
    /// Reverses the range `start..end` of entity `entity`'s list.
    pub list_reverse: fn(&mut S, usize, usize, usize),
    /// Removes and returns the range `start..end` of entity `entity`'s list.
    pub sublist_remove: fn(&mut S, usize, usize, usize) -> Vec<V>,
    /// Inserts elements into entity `entity`'s list starting at a position.
    pub sublist_insert: fn(&mut S, usize, usize, Vec<V>),
    /// Removes and returns the element at `(entity, position)` for ruin moves.
    pub ruin_remove: fn(&mut S, usize, usize) -> V,
    /// Inserts an element at `(entity, position)` for ruin moves.
    pub ruin_insert: fn(&mut S, usize, usize, V),
    /// The element with the given source index (`0..element_count`).
    pub index_to_element: fn(&S, usize) -> V,
    /// Stable identity key for a list element. The per-run runtime binder
    /// resolves these keys to declared source indexes once; it never scans
    /// payloads by `PartialEq` during construction.
    pub element_source_key: fn(&S, &V) -> usize,
    /// Number of entities that own a list.
    pub entity_count: fn(&S) -> usize,
    /// Distance meter between positions of different entities, for nearby list
    /// selection.
    pub cross_distance_meter: DM,
    /// Distance meter between positions within one entity, for nearby list
    /// selection.
    pub intra_distance_meter: IDM,
    /// Name of the list variable.
    pub variable_name: &'static str,
    /// Index of the owning entity's descriptor.
    pub descriptor_index: usize,
    /// Whole-route getter; required with the other route hooks for k-opt.
    pub route_get_fn: Option<fn(&S, usize) -> Vec<usize>>,
    /// Replaces an entity's whole route in one mutation; required by k-opt and
    /// Clarke-Wright construction.
    pub route_set_fn: Option<fn(&mut S, usize, Vec<usize>)>,
    /// Depot of an entity's route, for route-local neighborhoods.
    pub route_depot_fn: Option<fn(&S, usize) -> usize>,
    /// Distance between two elements on an entity's route.
    pub route_distance_fn: Option<fn(&S, usize, usize, usize) -> i64>,
    /// Whether a candidate route for an entity is feasible.
    pub route_feasible_fn: Option<fn(&S, usize, &[usize]) -> bool>,
    /// Projects a declaration to its route node, independent of the source key.
    pub savings_node_fn: Option<fn(&V) -> usize>,
    /// Depot of an entity for Clarke-Wright savings.
    pub savings_depot_fn: Option<fn(&S, usize) -> usize>,
    /// Metric class of an entity; owners in one class share depot and distance
    /// behavior for savings.
    pub savings_metric_class_fn: Option<fn(&S, usize) -> usize>,
    /// Distance between two elements for an entity's savings computation.
    pub savings_distance_fn: Option<fn(&S, usize, usize, usize) -> i64>,
    /// Whether a candidate route for an entity is feasible during savings
    /// construction.
    pub savings_feasible_fn: Option<fn(&S, usize, &[usize]) -> bool>,
    /// Whether `savings_feasible_fn` answers the same for every entity of one
    /// savings metric class; Clarke-Wright then asks one entity per class.
    pub savings_feasible_shared_by_metric_class: bool,
    /// Reads an entity's planning list; ruin-and-recreate passes it to the
    /// score director to learn how list edits to different entities couple.
    /// `None` until set with [`with_list_field`](Self::with_list_field).
    pub list_field: Option<ListField<S>>,
    /// Nearest neighbours for bounded Clarke-Wright savings: given an entity,
    /// element values and `k`, appends for each value, in order, the indexes
    /// (into the values) of its `min(k, len - 1)` nearest other values by
    /// savings distance, nearest first, ties by lower index.
    pub savings_neighbors_fn: Option<fn(&S, usize, &[usize], usize, &mut Vec<usize>)>,
    /// The entity whose list must hold an element, when the model restricts
    /// ownership; `None` from the hook means any entity.
    pub element_owner_fn: Option<fn(&S, &V) -> Option<usize>>,
    /// Construction order key of an element; lower keys are placed first.
    pub construction_element_order_key: Option<fn(&S, &V) -> i64>,
    /// Duration of an element for precedence-aware list moves.
    pub precedence_duration_fn: Option<fn(&S, &V) -> usize>,
    /// The precedence-successor or element-group hook; the two exclude each
    /// other, so they share one field read through `element_relation`.
    element_relation_fn: Option<fn(&S, &V, &mut Vec<V>)>,
    element_relation: ElementRelation,
    /// Set only on macro-generated `usize` slots: reads the slot's own hooks
    /// as `usize` hooks for direct field access, so they are not stored twice.
    pub(crate) generated: Option<fn(&Self) -> GeneratedListHooks<S>>,
    _phantom: PhantomData<(fn() -> S, fn() -> V)>,
}

pub(crate) struct GeneratedListHooks<S> {
    pub(crate) source_key: fn(&S, &usize) -> usize,
    pub(crate) index_to_element: fn(&S, usize) -> usize,
    pub(crate) owner: Option<fn(&S, &usize) -> Option<usize>>,
    pub(crate) successors: Option<fn(&S, &usize, &mut Vec<usize>)>,
}

impl<S> Copy for GeneratedListHooks<S> {}

impl<S> Clone for GeneratedListHooks<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, DM, IDM> ListVariableSlot<S, usize, DM, IDM> {
    /// Binds the macro-generated list field to direct solution access.
    #[doc(hidden)]
    pub fn with_generated_list_access(mut self) -> Self {
        self.generated = Some(|slot| GeneratedListHooks {
            source_key: slot.element_source_key,
            index_to_element: slot.index_to_element,
            owner: slot.element_owner_fn,
            successors: slot.precedence_successors_fn(),
        });
        self
    }
}

/// Which relation the shared element-relation hook of a slot declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ElementRelation {
    Precedence,
    Groups,
}

impl<S, V, DM: Clone, IDM: Clone> Clone for ListVariableSlot<S, V, DM, IDM> {
    fn clone(&self) -> Self {
        Self {
            entity_type_name: self.entity_type_name,
            element_count: self.element_count,
            assigned_elements: self.assigned_elements,
            list_len: self.list_len,
            list_remove: self.list_remove,
            list_insert: self.list_insert,
            list_get: self.list_get,
            list_set: self.list_set,
            list_reverse: self.list_reverse,
            sublist_remove: self.sublist_remove,
            sublist_insert: self.sublist_insert,
            ruin_remove: self.ruin_remove,
            ruin_insert: self.ruin_insert,
            index_to_element: self.index_to_element,
            element_source_key: self.element_source_key,
            entity_count: self.entity_count,
            cross_distance_meter: self.cross_distance_meter.clone(),
            intra_distance_meter: self.intra_distance_meter.clone(),
            variable_name: self.variable_name,
            descriptor_index: self.descriptor_index,
            route_get_fn: self.route_get_fn,
            route_set_fn: self.route_set_fn,
            route_depot_fn: self.route_depot_fn,
            route_distance_fn: self.route_distance_fn,
            route_feasible_fn: self.route_feasible_fn,
            savings_node_fn: self.savings_node_fn,
            savings_depot_fn: self.savings_depot_fn,
            savings_metric_class_fn: self.savings_metric_class_fn,
            savings_distance_fn: self.savings_distance_fn,
            savings_feasible_fn: self.savings_feasible_fn,
            savings_feasible_shared_by_metric_class: self.savings_feasible_shared_by_metric_class,
            list_field: self.list_field,
            savings_neighbors_fn: self.savings_neighbors_fn,
            element_owner_fn: self.element_owner_fn,
            construction_element_order_key: self.construction_element_order_key,
            precedence_duration_fn: self.precedence_duration_fn,
            element_relation_fn: self.element_relation_fn,
            element_relation: self.element_relation,
            generated: self.generated,
            _phantom: PhantomData,
        }
    }
}

impl<S, V, DM, IDM> ListVariableSlot<S, V, DM, IDM> {
    /// Builds a slot from the required list operations and the optional route
    /// and savings hooks; ownership, construction-order and precedence hooks
    /// start unset.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        entity_type_name: &'static str,
        element_count: fn(&S) -> usize,
        assigned_elements: fn(&S) -> Vec<V>,
        list_len: fn(&S, usize) -> usize,
        list_remove: fn(&mut S, usize, usize) -> Option<V>,
        list_insert: fn(&mut S, usize, usize, V),
        list_get: fn(&S, usize, usize) -> Option<V>,
        list_set: fn(&mut S, usize, usize, V),
        list_reverse: fn(&mut S, usize, usize, usize),
        sublist_remove: fn(&mut S, usize, usize, usize) -> Vec<V>,
        sublist_insert: fn(&mut S, usize, usize, Vec<V>),
        ruin_remove: fn(&mut S, usize, usize) -> V,
        ruin_insert: fn(&mut S, usize, usize, V),
        index_to_element: fn(&S, usize) -> V,
        element_source_key: fn(&S, &V) -> usize,
        entity_count: fn(&S) -> usize,
        cross_distance_meter: DM,
        intra_distance_meter: IDM,
        variable_name: &'static str,
        descriptor_index: usize,
        route_get_fn: Option<fn(&S, usize) -> Vec<usize>>,
        route_set_fn: Option<fn(&mut S, usize, Vec<usize>)>,
        route_depot_fn: Option<fn(&S, usize) -> usize>,
        route_distance_fn: Option<fn(&S, usize, usize, usize) -> i64>,
        route_feasible_fn: Option<fn(&S, usize, &[usize]) -> bool>,
        savings_depot_fn: Option<fn(&S, usize) -> usize>,
        savings_metric_class_fn: Option<fn(&S, usize) -> usize>,
        savings_distance_fn: Option<fn(&S, usize, usize, usize) -> i64>,
        savings_feasible_fn: Option<fn(&S, usize, &[usize]) -> bool>,
    ) -> Self {
        Self {
            entity_type_name,
            element_count,
            assigned_elements,
            list_len,
            list_remove,
            list_insert,
            list_get,
            list_set,
            list_reverse,
            sublist_remove,
            sublist_insert,
            ruin_remove,
            ruin_insert,
            index_to_element,
            element_source_key,
            entity_count,
            cross_distance_meter,
            intra_distance_meter,
            variable_name,
            descriptor_index,
            route_get_fn,
            route_set_fn,
            route_depot_fn,
            route_distance_fn,
            route_feasible_fn,
            savings_node_fn: None,
            savings_depot_fn,
            savings_metric_class_fn,
            savings_distance_fn,
            savings_feasible_fn,
            savings_feasible_shared_by_metric_class: false,
            list_field: None,
            savings_neighbors_fn: None,
            element_owner_fn: None,
            construction_element_order_key: None,
            precedence_duration_fn: None,
            element_relation_fn: None,
            element_relation: ElementRelation::Precedence,
            generated: None,
            _phantom: PhantomData,
        }
    }

    /// Maps a borrowed element to the node used by savings and route replacement.
    /// Required for Clarke-Wright. This need not equal the element source key.
    pub fn with_savings_node_fn(mut self, node: fn(&V) -> usize) -> Self {
        self.savings_node_fn = Some(node);
        self
    }

    /// Declares whether `savings_feasible_fn` answers the same for every
    /// entity of one savings metric class.
    pub fn with_savings_feasible_shared_by_metric_class(mut self, shared: bool) -> Self {
        self.savings_feasible_shared_by_metric_class = shared;
        self
    }

    /// Sets the reader of an entity's planning list.
    pub fn with_list_field(mut self, list_field: ListField<S>) -> Self {
        self.list_field = Some(list_field);
        self
    }

    /// Sets the nearest-neighbour hook bounded Clarke-Wright savings use.
    pub fn with_savings_neighbors_fn(
        mut self,
        savings_neighbors_fn: Option<fn(&S, usize, &[usize], usize, &mut Vec<usize>)>,
    ) -> Self {
        self.savings_neighbors_fn = savings_neighbors_fn;
        self
    }

    /// Sets the element ownership hook.
    pub fn with_element_owner_fn(
        mut self,
        element_owner_fn: Option<fn(&S, &V) -> Option<usize>>,
    ) -> Self {
        self.element_owner_fn = element_owner_fn;
        self
    }

    /// Sets the construction order key hook.
    pub fn with_construction_element_order_key(
        mut self,
        construction_element_order_key: Option<fn(&S, &V) -> i64>,
    ) -> Self {
        self.construction_element_order_key = construction_element_order_key;
        self
    }

    /// Sets both precedence hooks.
    pub fn with_precedence_hooks(
        mut self,
        duration_fn: Option<fn(&S, &V) -> usize>,
        successors_fn: Option<fn(&S, &V, &mut Vec<V>)>,
    ) -> Self {
        assert!(
            successors_fn.is_none() || self.element_group_fn().is_none(),
            "a list variable cannot combine precedence successors with element groups"
        );
        self.precedence_duration_fn = duration_fn;
        if successors_fn.is_some() || self.element_relation == ElementRelation::Precedence {
            self.element_relation_fn = successors_fn;
            self.element_relation = ElementRelation::Precedence;
        }
        self
    }

    /// Sets the element group hook: it appends the members of an element's
    /// group, in order and including the element, and nothing for an element
    /// without a group. Members of one group move together and share one
    /// owner.
    pub fn with_element_group_fn(
        mut self,
        element_group_fn: Option<fn(&S, &V, &mut Vec<V>)>,
    ) -> Self {
        assert!(
            element_group_fn.is_none() || self.precedence_successors_fn().is_none(),
            "a list variable cannot combine element groups with precedence successors"
        );
        if element_group_fn.is_some() || self.element_relation == ElementRelation::Groups {
            self.element_relation_fn = element_group_fn;
            self.element_relation = ElementRelation::Groups;
        }
        self
    }

    /// The hook appending an element's precedence successors, if declared.
    pub fn precedence_successors_fn(&self) -> Option<fn(&S, &V, &mut Vec<V>)> {
        self.element_relation_fn
            .filter(|_| self.element_relation == ElementRelation::Precedence)
    }

    /// The hook appending an element's group members, if declared.
    pub fn element_group_fn(&self) -> Option<fn(&S, &V, &mut Vec<V>)> {
        self.element_relation_fn
            .filter(|_| self.element_relation == ElementRelation::Groups)
    }

    /// Whether this slot matches the given entity class and variable name;
    /// `None` matches any.
    pub fn matches_target(&self, entity_class: Option<&str>, variable_name: Option<&str>) -> bool {
        entity_class.is_none_or(|name| name == self.entity_type_name)
            && variable_name.is_none_or(|name| name == self.variable_name)
    }

    /// Whether fewer elements are assigned than exist.
    pub fn has_unassigned_elements(&self, solution: &S) -> bool {
        (self.assigned_elements)(solution).len() < (self.element_count)(solution)
    }

    /// Whether any entity's list is non-empty.
    pub fn has_list_content(&self, solution: &S) -> bool {
        (0..(self.entity_count)(solution))
            .any(|entity_index| (self.list_len)(solution, entity_index) > 0)
    }

    /// Whether the route-replacement and savings node, depot, distance and
    /// feasibility hooks needed by Clarke-Wright construction are present.
    pub fn supports_clarke_wright(&self) -> bool {
        self.route_set_fn.is_some()
            && self.savings_node_fn.is_some()
            && self.savings_depot_fn.is_some()
            && self.savings_distance_fn.is_some()
            && self.savings_feasible_fn.is_some()
    }

    /// Whether the route getter, setter, depot and distance hooks needed by
    /// k-opt are present.
    pub fn supports_k_opt(&self) -> bool {
        self.route_get_fn.is_some()
            && self.route_set_fn.is_some()
            && self.route_depot_fn.is_some()
            && self.route_distance_fn.is_some()
    }

    /// Whether ruin moves are available; always `true`.
    pub fn supports_ruin(&self) -> bool {
        true
    }

    /// Whether both precedence hooks are present.
    pub fn supports_precedence_moves(&self) -> bool {
        self.precedence_duration_fn.is_some() && self.precedence_successors_fn().is_some()
    }
}

impl<S, V, DM: fmt::Debug, IDM: fmt::Debug> fmt::Debug for ListVariableSlot<S, V, DM, IDM> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListVariableSlot")
            .field("entity_type_name", &self.entity_type_name)
            .field("variable_name", &self.variable_name)
            .field("descriptor_index", &self.descriptor_index)
            .finish()
    }
}
