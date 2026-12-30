//! Monomorphized constraint set for zero-erasure incremental scoring.
//!
//! This module provides the `ConstraintSet` trait which enables fully
//! monomorphized constraint evaluation without virtual dispatch.

use solverforge_core::score::Score;
use solverforge_core::ConstraintRef;

use super::super::analysis::{ConstraintAnalysis, DetailedConstraintMatch};
use super::edit_coupling::{EditCoupling, ListField};
use super::metadata::{deduplicate_constraint_metadata, ConstraintMetadata, ConstraintResult};
use super::weighting::{scale_contribution, scale_contribution_parts};
use crate::constraint::score_sum::checked;

/// Marks a type as one constraint.
///
/// Every [`IncrementalConstraint`] is also a one-constraint [`ConstraintSet`]
/// through a blanket impl. Tuples of constraint sets and constraint-set
/// chains are constraint sets through their own impls, and without this
/// marker the compiler could not tell those impls apart from the blanket one.
/// A hand-written constraint adds the empty
/// `impl SingleConstraint for MyConstraint {}` next to its
/// `IncrementalConstraint` impl. Never implement it for a tuple, a chain or
/// any other type that holds several constraints: that type is already a
/// `ConstraintSet`, and the marker would claim it is one constraint.
pub trait SingleConstraint {}

/// One named constraint whose score is kept up to date incrementally.
///
/// The fluent constraint stream API builds these; implement it directly for
/// a constraint the streams cannot express. A score director drives it as
/// follows, and an implementation must uphold every point:
///
/// - `initialize` is called on a fresh or [`reset`](Self::reset) constraint
///   before any notification, and returns the same score as
///   [`evaluate`](Self::evaluate) on that solution.
/// - When a planning variable of entity `entity_index` in the entity class
///   `descriptor_index` changes, `on_retract` is called once with the
///   solution still in its old state, and `on_insert` once after the change.
///   `on_retract` returns the negation of the score the entity's matches
///   currently contribute and `on_insert` the score they contribute after the
///   change. `initialize` plus every delta returned since must always equal
///   `evaluate` on the current solution.
/// - Entity indexes are local to their entity class. A notification for an
///   entity class the constraint does not read returns zero.
/// - `reset` drops all retained state; `initialize` is called again before
///   the next notification.
/// - `constraint_ref` returns the same reference for the constraint's whole
///   life, and `is_hard` agrees with every other constraint sharing that
///   full reference; conflicting hardness panics when the set's metadata is
///   built.
///
/// See `docs/extend-scoring.md` for a worked example.
pub trait IncrementalConstraint<S, Sc: Score>: SingleConstraint + Send + Sync {
    /// Borrow the first available acyclic timing for this list descriptor.
    fn precedence_timing(&self, _descriptor: usize) -> Option<crate::PrecedenceTiming<'_>> {
        None
    }

    /// Borrow the edited solution and simultaneous cuts after the first owner's
    /// shadow update, immediately before inserting that owner. Scoring and
    /// weighting remain on the ordinary insert path.
    fn prepare_list_splices(
        &mut self,
        solution: &S,
        descriptor: usize,
        splices: &[crate::ListSplice],
    ) {
        let _ = (solution, descriptor, splices);
    }
    /// Append directly penalized source indices for this descriptor; return rows inspected.
    /// Only visit indices in `subset` when present. If supplied, weights
    /// on a set are in structural slot order; disabled terminals contribute nothing.
    fn append_penalized_rows(
        &self,
        solution: &S,
        descriptor: usize,
        subset: Option<&[usize]>,
        rows: &mut Vec<usize>,
    ) -> usize {
        let _ = (solution, descriptor, subset, rows);
        0
    }

    /// Append complete groups from retained sequence penalties, returning rows inspected.
    fn append_penalized_sequences(
        &self,
        descriptor: usize,
        members: &mut Vec<crate::SequenceMember>,
    ) -> usize {
        let _ = (descriptor, members);
        0
    }

    /// Computes this constraint's whole score from scratch, without reading
    /// or changing retained state.
    fn evaluate(&self, solution: &S) -> Sc;

    /// Returns the number of matches for this constraint in `solution`.
    fn match_count(&self, solution: &S) -> usize;

    /// Builds retained state from `solution` and returns the constraint's
    /// whole score, equal to [`evaluate`](Self::evaluate).
    fn initialize(&mut self, solution: &S) -> Sc;

    /// Called after entity `entity_index` of entity class `descriptor_index`
    /// changed; returns the score its matches now add.
    fn on_insert(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc;

    /// Called before entity `entity_index` of entity class
    /// `descriptor_index` changes; returns the negation of the score its
    /// matches currently contribute.
    fn on_retract(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc;

    /// `on_insert` returning the delta unchecked with a flag that is set when a
    /// level overflowed, so an enclosing set or director can sum several deltas
    /// and check once. The default delegates to `on_insert`, which checks itself.
    #[doc(hidden)]
    #[inline]
    fn on_insert_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
    ) -> (Sc, bool) {
        (
            self.on_insert(solution, entity_index, descriptor_index),
            false,
        )
    }

    /// `on_retract` returning the delta unchecked with a flag that is set when a
    /// level overflowed, so an enclosing set or director can sum several deltas
    /// and check once. The default delegates to `on_retract`, which checks itself.
    #[doc(hidden)]
    #[inline]
    fn on_retract_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
    ) -> (Sc, bool) {
        (
            self.on_retract(solution, entity_index, descriptor_index),
            false,
        )
    }

    /// Drops all retained state. `initialize` runs again before the next
    /// notification.
    fn reset(&mut self);

    /// Returns the constraint's reference (package and name), the same for
    /// its whole life.
    fn constraint_ref(&self) -> &ConstraintRef;

    /// Returns the constraint's name.
    fn name(&self) -> &str {
        &self.constraint_ref().name
    }

    /// Returns whether this is a hard constraint. Every constraint sharing
    /// this constraint's full reference must agree.
    fn is_hard(&self) -> bool {
        false
    }

    /// Returns each match with the entities that justify it, for score
    /// explanation. The default returns no matches.
    fn get_matches<'a>(&'a self, _solution: &S) -> Vec<DetailedConstraintMatch<'a, Sc>> {
        Vec::new()
    }

    /// How this constraint couples list edits to different entities of the
    /// entity class `descriptor_index`, whose planning lists `list` reads.
    /// Read on cold paths only. The default,
    /// [`EditCoupling::Coupled`], is correct for every constraint.
    fn edit_coupling(
        &self,
        _solution: &S,
        _descriptor_index: usize,
        _list: ListField<S>,
    ) -> EditCoupling {
        EditCoupling::Coupled
    }

    /// Weighted counterparts of the scoring methods.
    ///
    /// `WeightedMode` score directors call these instead of the unweighted
    /// methods. Each receives this constraint's bound multiplier and the
    /// defaults scale the whole contribution by it, which is exact because
    /// integer scaling is linear: the scaled sum of match scores equals the sum of
    /// scaled match scores. Retained state therefore stays unweighted, and the
    /// unweighted methods never see a multiplier.
    #[inline]
    fn evaluate_weighted(&self, solution: &S, multiplier: u32) -> Sc {
        scale_contribution(self.evaluate(solution), multiplier)
    }

    /// Weighted [`initialize`](Self::initialize): the initial score scaled by `multiplier`.
    #[inline]
    fn initialize_weighted(&mut self, solution: &S, multiplier: u32) -> Sc {
        scale_contribution(self.initialize(solution), multiplier)
    }

    /// Weighted [`on_insert`](Self::on_insert): the insert delta scaled by `multiplier`.
    #[inline]
    fn on_insert_weighted(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multiplier: u32,
    ) -> Sc {
        checked(self.on_insert_weighted_overflowing(
            solution,
            entity_index,
            descriptor_index,
            multiplier,
        ))
    }

    /// `on_insert_weighted` returning the contribution unchecked with an overflow flag;
    /// see `on_insert_overflowing`.
    #[doc(hidden)]
    #[inline]
    fn on_insert_weighted_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multiplier: u32,
    ) -> (Sc, bool) {
        scale_contribution_parts(
            self.on_insert_overflowing(solution, entity_index, descriptor_index),
            multiplier,
        )
    }

    /// Weighted [`on_retract`](Self::on_retract): the retract delta scaled by `multiplier`.
    #[inline]
    fn on_retract_weighted(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multiplier: u32,
    ) -> Sc {
        checked(self.on_retract_weighted_overflowing(
            solution,
            entity_index,
            descriptor_index,
            multiplier,
        ))
    }

    /// `on_retract_weighted` returning the contribution unchecked with an overflow flag;
    /// see `on_insert_overflowing`.
    #[doc(hidden)]
    #[inline]
    fn on_retract_weighted_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multiplier: u32,
    ) -> (Sc, bool) {
        scale_contribution_parts(
            self.on_retract_overflowing(solution, entity_index, descriptor_index),
            multiplier,
        )
    }

    /// Weighted [`get_matches`](Self::get_matches): every match score scaled by
    /// `multiplier`.
    fn get_matches_weighted<'a>(
        &'a self,
        solution: &S,
        multiplier: u32,
    ) -> Vec<DetailedConstraintMatch<'a, Sc>> {
        let mut matches = self.get_matches(solution);
        for detailed in &mut matches {
            detailed.score = scale_contribution(detailed.score, multiplier);
        }
        matches
    }
}

mod set;
pub use set::ConstraintSet;
