use std::fmt;

use super::value_source::ValueSource;

pub(crate) type ScalarGetter<S> = fn(&S, usize, usize) -> Option<usize>;
pub(crate) type ScalarSetter<S> = fn(&mut S, usize, usize, Option<usize>);
pub(crate) type ScalarCandidateValues<S> = for<'a> fn(&'a S, usize, usize) -> &'a [usize];
pub(crate) type NearbyValueDistanceMeter<S> = fn(&S, usize, usize, usize) -> Option<f64>;
pub(crate) type NearbyEntityDistanceMeter<S> = fn(&S, usize, usize, usize) -> Option<f64>;
pub(crate) type ConstructionEntityOrderKey<S> = fn(&S, usize, usize) -> Option<i64>;
pub(crate) type ConstructionValueOrderKey<S> = fn(&S, usize, usize, usize) -> Option<i64>;
pub(crate) type SearchEntityOrderKey<S> = fn(&S, usize, usize) -> Option<i64>;
pub(crate) type SearchValueOrderKey<S> = fn(&S, usize, usize, usize) -> Option<i64>;

/// Function-pointer access to one scalar planning variable of a typed
/// model. Values are indexes into the variable's value source; `None` means
/// unassigned.
pub struct ScalarVariableSlot<S> {
    /// Index of the owning entity's descriptor.
    pub descriptor_index: usize,
    /// Index of the variable within its entity.
    pub variable_index: usize,
    /// Type name of the owning entity.
    pub entity_type_name: &'static str,
    /// Number of entities in the owning collection.
    pub entity_count: fn(&S) -> usize,
    /// Name of the variable.
    pub variable_name: &'static str,
    /// Reads the value of `(entity_index, variable_index)`.
    pub getter: ScalarGetter<S>,
    /// Writes the value of `(entity_index, variable_index)`.
    pub setter: ScalarSetter<S>,
    /// Where the legal values come from.
    pub value_source: ValueSource<S>,
    /// Whether `None` (unassigned) is a legal value.
    pub allows_unassigned: bool,
    /// Candidate values per entity that replace the value source when
    /// enumerating candidates; legality still follows the value source.
    pub candidate_values: Option<ScalarCandidateValues<S>>,
    /// Nearby value candidates per entity; enables nearby change moves.
    pub nearby_value_candidates: Option<ScalarCandidateValues<S>>,
    /// Nearby entity candidates per entity; enables nearby swap moves.
    pub nearby_entity_candidates: Option<ScalarCandidateValues<S>>,
    /// Distance from an entity to a value, ranking nearby value candidates.
    pub nearby_value_distance_meter: Option<NearbyValueDistanceMeter<S>>,
    /// Distance between two entities, ranking nearby entity candidates.
    pub nearby_entity_distance_meter: Option<NearbyEntityDistanceMeter<S>>,
    /// Construction order key of an entity.
    pub construction_entity_order_key: Option<ConstructionEntityOrderKey<S>>,
    /// Construction order key of a value for an entity.
    pub construction_value_order_key: Option<ConstructionValueOrderKey<S>>,
    /// Local-search order key of an entity; lower keys are tried first.
    pub search_entity_order_key: Option<SearchEntityOrderKey<S>>,
    /// Local-search order key of a value for an entity; lower keys are tried
    /// first.
    pub search_value_order_key: Option<SearchValueOrderKey<S>>,
}

impl<S> Clone for ScalarVariableSlot<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for ScalarVariableSlot<S> {}

impl<S> ScalarVariableSlot<S> {
    /// Builds a slot from its required accessors; every optional hook starts
    /// unset.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        descriptor_index: usize,
        variable_index: usize,
        entity_type_name: &'static str,
        entity_count: fn(&S) -> usize,
        variable_name: &'static str,
        getter: ScalarGetter<S>,
        setter: ScalarSetter<S>,
        value_source: ValueSource<S>,
        allows_unassigned: bool,
    ) -> Self {
        Self {
            descriptor_index,
            variable_index,
            entity_type_name,
            entity_count,
            variable_name,
            getter,
            setter,
            value_source,
            allows_unassigned,
            candidate_values: None,
            nearby_value_candidates: None,
            nearby_entity_candidates: None,
            nearby_value_distance_meter: None,
            nearby_entity_distance_meter: None,
            construction_entity_order_key: None,
            construction_value_order_key: None,
            search_entity_order_key: None,
            search_value_order_key: None,
        }
    }

    /// Sets the nearby value distance meter.
    pub fn with_nearby_value_distance_meter(mut self, meter: NearbyValueDistanceMeter<S>) -> Self {
        self.nearby_value_distance_meter = Some(meter);
        self
    }

    /// Sets the candidate values provider.
    pub fn with_candidate_values(mut self, provider: ScalarCandidateValues<S>) -> Self {
        self.candidate_values = Some(provider);
        self
    }

    /// Sets the nearby value candidates provider.
    pub fn with_nearby_value_candidates(mut self, provider: ScalarCandidateValues<S>) -> Self {
        self.nearby_value_candidates = Some(provider);
        self
    }

    /// Sets the nearby entity candidates provider.
    pub fn with_nearby_entity_candidates(mut self, provider: ScalarCandidateValues<S>) -> Self {
        self.nearby_entity_candidates = Some(provider);
        self
    }

    /// Sets the nearby entity distance meter.
    pub fn with_nearby_entity_distance_meter(
        mut self,
        meter: NearbyEntityDistanceMeter<S>,
    ) -> Self {
        self.nearby_entity_distance_meter = Some(meter);
        self
    }

    /// Sets the construction entity order key.
    pub fn with_construction_entity_order_key(
        mut self,
        order_key: ConstructionEntityOrderKey<S>,
    ) -> Self {
        self.construction_entity_order_key = Some(order_key);
        self
    }

    /// Sets the construction value order key.
    pub fn with_construction_value_order_key(
        mut self,
        order_key: ConstructionValueOrderKey<S>,
    ) -> Self {
        self.construction_value_order_key = Some(order_key);
        self
    }

    /// Sets the local-search entity order key.
    pub fn with_search_entity_order_key(mut self, order_key: SearchEntityOrderKey<S>) -> Self {
        self.search_entity_order_key = Some(order_key);
        self
    }

    /// Sets the local-search value order key.
    pub fn with_search_value_order_key(mut self, order_key: SearchValueOrderKey<S>) -> Self {
        self.search_value_order_key = Some(order_key);
        self
    }

    /// Whether this slot matches the given entity class and variable name;
    /// `None` matches any.
    pub fn matches_target(&self, entity_class: Option<&str>, variable_name: Option<&str>) -> bool {
        entity_class.is_none_or(|name| name == self.entity_type_name)
            && variable_name.is_none_or(|name| name == self.variable_name)
    }

    /// Whether nearby value candidates are present.
    pub fn supports_nearby_change(&self) -> bool {
        self.nearby_value_candidates.is_some()
    }

    /// Whether nearby entity candidates are present.
    pub fn supports_nearby_swap(&self) -> bool {
        self.nearby_entity_candidates.is_some()
    }

    /// The entity's current value.
    pub fn current_value(&self, solution: &S, entity_index: usize) -> Option<usize> {
        (self.getter)(solution, entity_index, self.variable_index)
    }

    /// Sets the entity's value.
    pub fn set_value(&self, solution: &mut S, entity_index: usize, value: Option<usize>) {
        (self.setter)(solution, entity_index, self.variable_index, value);
    }

    /// Every legal value for the entity, per the value source.
    pub fn values_for_entity(&self, solution: &S, entity_index: usize) -> Vec<usize> {
        match self.value_source {
            ValueSource::Empty => Vec::new(),
            ValueSource::CountableRange { from, to } => (from..to).collect(),
            ValueSource::SolutionCount {
                count_fn,
                provider_index,
            } => (0..count_fn(solution, provider_index)).collect(),
            ValueSource::EntitySlice { values_for_entity } => {
                values_for_entity(solution, entity_index, self.variable_index).to_vec()
            }
        }
    }

    /// Candidate values for the entity, at most `value_candidate_limit` when
    /// set: the candidate values provider when present, else the value source.
    pub fn candidate_values_for_entity(
        &self,
        solution: &S,
        entity_index: usize,
        value_candidate_limit: Option<usize>,
    ) -> Vec<usize> {
        let mut values = Vec::new();
        self.extend_candidate_values_for_entity(
            solution,
            entity_index,
            value_candidate_limit,
            &mut values,
        );
        values
    }

    /// Appends [`Self::candidate_values_for_entity`] to `values` in one bulk
    /// copy, so a caller refilling its own buffer allocates at most once.
    pub(crate) fn extend_candidate_values_for_entity(
        &self,
        solution: &S,
        entity_index: usize,
        value_candidate_limit: Option<usize>,
        values: &mut Vec<usize>,
    ) {
        match self.candidate_values_of(solution, entity_index, value_candidate_limit) {
            CandidateValues::Slice(slice) => values.extend_from_slice(slice),
            CandidateValues::Range(range) => values.extend(range),
        }
    }

    /// Visits [`Self::candidate_values_for_entity`] in order without
    /// collecting them.
    pub(crate) fn visit_candidate_values_for_entity(
        &self,
        solution: &S,
        entity_index: usize,
        value_candidate_limit: Option<usize>,
        visit: &mut dyn FnMut(usize),
    ) {
        match self.candidate_values_of(solution, entity_index, value_candidate_limit) {
            CandidateValues::Slice(slice) => slice.iter().for_each(|&value| visit(value)),
            CandidateValues::Range(range) => range.for_each(visit),
        }
    }

    pub(in crate::builder::context) fn candidate_values_of<'a>(
        &self,
        solution: &'a S,
        entity_index: usize,
        value_candidate_limit: Option<usize>,
    ) -> CandidateValues<'a> {
        let limit = value_candidate_limit.unwrap_or(usize::MAX);
        let truncate = |values: &'a [usize]| &values[..limit.min(values.len())];
        if let Some(provider) = self.candidate_values {
            return CandidateValues::Slice(truncate(provider(
                solution,
                entity_index,
                self.variable_index,
            )));
        }
        match self.value_source {
            ValueSource::Empty => CandidateValues::Range(0..0),
            ValueSource::CountableRange { from, to } => {
                CandidateValues::Range(from..from.saturating_add(limit).min(to))
            }
            ValueSource::SolutionCount {
                count_fn,
                provider_index,
            } => CandidateValues::Range(0..limit.min(count_fn(solution, provider_index))),
            ValueSource::EntitySlice { values_for_entity } => CandidateValues::Slice(truncate(
                values_for_entity(solution, entity_index, self.variable_index),
            )),
        }
    }

    /// Whether the value source offers any value for the entity.
    pub fn has_values_for_entity(&self, solution: &S, entity_index: usize) -> bool {
        match self.value_source {
            ValueSource::Empty => false,
            ValueSource::CountableRange { from, to } => from < to,
            ValueSource::SolutionCount {
                count_fn,
                provider_index,
            } => count_fn(solution, provider_index) > 0,
            ValueSource::EntitySlice { values_for_entity } => {
                !values_for_entity(solution, entity_index, self.variable_index).is_empty()
            }
        }
    }

    /// Whether `candidate` is legal for the entity: `None` when unassigned
    /// values are allowed, otherwise a value in the value source.
    pub fn value_is_legal(
        &self,
        solution: &S,
        entity_index: usize,
        candidate: Option<usize>,
    ) -> bool {
        let Some(value) = candidate else {
            return self.allows_unassigned;
        };
        match self.value_source {
            ValueSource::Empty => false,
            ValueSource::CountableRange { from, to } => from <= value && value < to,
            ValueSource::SolutionCount {
                count_fn,
                provider_index,
            } => value < count_fn(solution, provider_index),
            ValueSource::EntitySlice { values_for_entity } => {
                values_for_entity(solution, entity_index, self.variable_index).contains(&value)
            }
        }
    }

    /// Nearby distance from the entity to `value`; `None` without a meter or
    /// when the meter returns `None`.
    pub fn nearby_value_distance(
        &self,
        solution: &S,
        entity_index: usize,
        value: usize,
    ) -> Option<f64> {
        self.nearby_value_distance_meter
            .and_then(|meter| meter(solution, entity_index, self.variable_index, value))
    }

    /// Nearby distance between two entities; `None` without a meter or when the
    /// meter returns `None`.
    pub fn nearby_entity_distance(
        &self,
        solution: &S,
        left_entity_index: usize,
        right_entity_index: usize,
    ) -> Option<f64> {
        self.nearby_entity_distance_meter.and_then(|meter| {
            meter(
                solution,
                left_entity_index,
                right_entity_index,
                self.variable_index,
            )
        })
    }

    /// Construction order key of the entity; `None` without the hook.
    pub fn construction_entity_order_key(&self, solution: &S, entity_index: usize) -> Option<i64> {
        self.construction_entity_order_key
            .and_then(|order_key| order_key(solution, entity_index, self.variable_index))
    }

    /// Construction order key of `value` for the entity; `None` without the
    /// hook.
    pub fn construction_value_order_key(
        &self,
        solution: &S,
        entity_index: usize,
        value: usize,
    ) -> Option<i64> {
        self.construction_value_order_key
            .and_then(|order_key| order_key(solution, entity_index, self.variable_index, value))
    }

    /// Local-search order key of the entity; `None` without the hook.
    pub fn search_entity_order_key(&self, solution: &S, entity_index: usize) -> Option<i64> {
        self.search_entity_order_key
            .and_then(|order_key| order_key(solution, entity_index, self.variable_index))
    }

    /// Local-search order key of `value` for the entity; `None` without the
    /// hook.
    pub fn search_value_order_key(
        &self,
        solution: &S,
        entity_index: usize,
        value: usize,
    ) -> Option<i64> {
        self.search_value_order_key
            .and_then(|order_key| order_key(solution, entity_index, self.variable_index, value))
    }
}

impl<S> fmt::Debug for ScalarVariableSlot<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScalarVariableSlot")
            .field("descriptor_index", &self.descriptor_index)
            .field("variable_index", &self.variable_index)
            .field("entity_type_name", &self.entity_type_name)
            .field("variable_name", &self.variable_name)
            .field("value_source", &self.value_source)
            .field("allows_unassigned", &self.allows_unassigned)
            .field("has_candidate_values", &self.candidate_values.is_some())
            .field(
                "has_nearby_value_candidates",
                &self.nearby_value_candidates.is_some(),
            )
            .field(
                "has_nearby_entity_candidates",
                &self.nearby_entity_candidates.is_some(),
            )
            .field(
                "has_nearby_value_distance_meter",
                &self.nearby_value_distance_meter.is_some(),
            )
            .field(
                "has_nearby_entity_distance_meter",
                &self.nearby_entity_distance_meter.is_some(),
            )
            .field(
                "has_construction_entity_order_key",
                &self.construction_entity_order_key.is_some(),
            )
            .field(
                "has_construction_value_order_key",
                &self.construction_value_order_key.is_some(),
            )
            .field(
                "has_search_entity_order_key",
                &self.search_entity_order_key.is_some(),
            )
            .field(
                "has_search_value_order_key",
                &self.search_value_order_key.is_some(),
            )
            .finish()
    }
}

/// The candidate values of one entity, already cut to the candidate limit.
pub(crate) enum CandidateValues<'a> {
    Slice(&'a [usize]),
    Range(std::ops::Range<usize>),
}

mod candidates;
