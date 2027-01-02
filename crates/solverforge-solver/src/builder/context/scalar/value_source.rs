use std::fmt;

use super::variable::{CandidateValues, ScalarCandidateValues};

/// Where a scalar variable's legal values come from. Values are indexes.
pub enum ValueSource<S> {
    /// No legal values.
    Empty,
    /// The values `from..to`.
    CountableRange {
        /// First value (inclusive).
        from: usize,
        /// End of the range (exclusive).
        to: usize,
    },
    /// The values `0..count_fn(solution, provider_index)`.
    SolutionCount {
        /// Returns the number of values in the provider collection.
        count_fn: fn(&S, usize) -> usize,
        /// Index of the provider collection passed to `count_fn`.
        provider_index: usize,
    },
    /// A per-entity slice of legal values.
    EntitySlice {
        /// Returns the legal values for `(entity_index, variable_index)`.
        values_for_entity: for<'a> fn(&'a S, usize, usize) -> &'a [usize],
    },
}

impl<S> ValueSource<S> {
    pub(super) fn candidates<'a>(
        &self,
        solution: &'a S,
        entity_index: usize,
        variable_index: usize,
        provider: Option<ScalarCandidateValues<S>>,
        value_candidate_limit: Option<usize>,
    ) -> CandidateValues<'a> {
        let limit = value_candidate_limit.unwrap_or(usize::MAX);
        let truncate = |values: &'a [usize]| &values[..limit.min(values.len())];
        if let Some(provider) = provider {
            return CandidateValues::Slice(truncate(provider(
                solution,
                entity_index,
                variable_index,
            )));
        }
        match *self {
            ValueSource::Empty => CandidateValues::Range(0..0),
            ValueSource::CountableRange { from, to } => {
                CandidateValues::Range(from..from.saturating_add(limit).min(to))
            }
            ValueSource::SolutionCount {
                count_fn,
                provider_index,
            } => CandidateValues::Range(0..limit.min(count_fn(solution, provider_index))),
            ValueSource::EntitySlice { values_for_entity } => CandidateValues::Slice(truncate(
                values_for_entity(solution, entity_index, variable_index),
            )),
        }
    }

    pub(super) fn is_legal(
        &self,
        solution: &S,
        entity_index: usize,
        variable_index: usize,
        allows_unassigned: bool,
        candidate: Option<usize>,
    ) -> bool {
        let Some(value) = candidate else {
            return allows_unassigned;
        };
        match *self {
            ValueSource::Empty => false,
            ValueSource::CountableRange { from, to } => from <= value && value < to,
            ValueSource::SolutionCount {
                count_fn,
                provider_index,
            } => value < count_fn(solution, provider_index),
            ValueSource::EntitySlice { values_for_entity } => {
                values_for_entity(solution, entity_index, variable_index).contains(&value)
            }
        }
    }
}

impl<S> Clone for ValueSource<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for ValueSource<S> {}

impl<S> fmt::Debug for ValueSource<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "ValueSource::Empty"),
            Self::CountableRange { from, to } => {
                write!(f, "ValueSource::CountableRange({from}..{to})")
            }
            Self::SolutionCount { provider_index, .. } => {
                write!(f, "ValueSource::SolutionCount(provider={provider_index})")
            }
            Self::EntitySlice { .. } => write!(f, "ValueSource::EntitySlice(..)"),
        }
    }
}
