use super::*;

/// A set of constraints that can be evaluated together.
///
/// `ConstraintSet` is implemented for each `IncrementalConstraint` as a singleton
/// set and for tuples of nested `ConstraintSet` values. This keeps composition
/// fully monomorphized without virtual dispatch.
pub trait ConstraintSet<S, Sc: Score>: Send + Sync {
    /// Borrow the first available acyclic timing for this list descriptor.
    fn precedence_timing_all(
        &self,
        _descriptor: usize,
        _weights: Option<&[u32]>,
    ) -> Option<crate::PrecedenceTiming<'_>> {
        None
    }

    /// Borrow the edited solution and simultaneous cuts after the first owner's
    /// shadow update, immediately before inserting that owner. Scoring and
    /// weighting remain on the ordinary insert path.
    fn prepare_list_splices_all(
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
    fn append_penalized_rows_all(
        &self,
        solution: &S,
        descriptor: usize,
        subset: Option<&[usize]>,
        weights: Option<&[u32]>,
        rows: &mut Vec<usize>,
    ) -> usize {
        let _ = (solution, descriptor, subset, weights, rows);
        0
    }

    /// Append retained sequence groups, omitting disabled slots. Returns rows inspected.
    fn append_penalized_sequences_all(
        &self,
        descriptor: usize,
        weights: Option<&[u32]>,
        members: &mut Vec<crate::SequenceMember>,
    ) -> usize {
        let _ = (descriptor, weights, members);
        0
    }

    /// Evaluates all constraints and returns the total score.
    fn evaluate_all(&self, solution: &S) -> Sc;

    /// Returns the number of constraints in this set.
    fn constraint_count(&self) -> usize;

    /// How the set's score couples list edits to different entities of the
    /// entity class `descriptor_index`: its most coupled constraint's
    /// [`IncrementalConstraint::edit_coupling`]. The default,
    /// [`EditCoupling::Coupled`], is correct for every set.
    fn edit_coupling_all(
        &self,
        _solution: &S,
        _descriptor_index: usize,
        _list: ListField<S>,
    ) -> EditCoupling {
        EditCoupling::Coupled
    }

    /// Returns deduplicated immutable metadata for constraints in this set.
    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>> {
        deduplicate_constraint_metadata(self.constraint_metadata_entries())
    }

    /// Returns one metadata entry per constraint in authored order, keeping
    /// duplicates.
    ///
    /// This is the method an implementation provides: tuples and chains build
    /// their entries from their members' entries, and
    /// [`constraint_metadata`](Self::constraint_metadata) deduplicates the
    /// result. A set of one constraint returns its single entry; a set that
    /// scores several named constraints returns one entry per name, in the
    /// order its terminals were authored.
    fn constraint_metadata_entries(&self) -> Vec<ConstraintMetadata<'_>>;

    /// Evaluates each constraint individually and returns per-constraint results.
    ///
    /// Useful for score explanation and debugging.
    fn evaluate_each<'a>(&'a self, solution: &S) -> Vec<ConstraintResult<'a, Sc>>;

    /// Evaluates each constraint with detailed match information.
    ///
    /// Returns per-constraint analysis including all matches with entity
    /// justifications. This enables full score explanation features.
    fn evaluate_detailed<'a>(&'a self, solution: &S) -> Vec<ConstraintAnalysis<'a, Sc>>;

    /// Initializes all constraints by inserting all entities.
    ///
    /// Must be called before using incremental methods.
    /// Returns the total score from initialization.
    fn initialize_all(&mut self, solution: &S) -> Sc;

    /// Called when an entity is inserted.
    ///
    /// Returns the total score delta from all constraints.
    ///
    /// # Arguments
    /// * `solution` - The planning solution
    /// * `entity_index` - Index of the entity within its class
    /// * `descriptor_index` - Index of the entity class (descriptor) being modified
    fn on_insert_all(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc;

    /// Called when an entity is retracted.
    ///
    /// Returns the total score delta from all constraints.
    ///
    /// # Arguments
    /// * `solution` - The planning solution
    /// * `entity_index` - Index of the entity within its class
    /// * `descriptor_index` - Index of the entity class (descriptor) being modified
    fn on_retract_all(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc;

    /// `on_insert_all` returning the delta unchecked with a flag that is set when a
    /// level overflowed, so an enclosing set or director can sum several deltas
    /// and check once. The default delegates to `on_insert_all`, which checks itself.
    #[doc(hidden)]
    #[inline]
    fn on_insert_all_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
    ) -> (Sc, bool) {
        (
            self.on_insert_all(solution, entity_index, descriptor_index),
            false,
        )
    }

    /// `on_retract_all` returning the delta unchecked with a flag that is set when a
    /// level overflowed, so an enclosing set or director can sum several deltas
    /// and check once. The default delegates to `on_retract_all`, which checks itself.
    #[doc(hidden)]
    #[inline]
    fn on_retract_all_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
    ) -> (Sc, bool) {
        (
            self.on_retract_all(solution, entity_index, descriptor_index),
            false,
        )
    }

    /// Resets all constraints for a new solving session.
    fn reset_all(&mut self);

    /// Runtime constraint weights.
    ///
    /// A set exposes `constraint_count()` weight slots: one per independently
    /// scored named constraint, in structural order (tuple and chain children
    /// left to right, shared-terminal scorers in authored order).
    /// `constraint_weight_refs` pushes each slot's constraint reference; every
    /// `*_weighted` method receives one multiplier per slot in that order and
    /// scales each slot's contribution by its multiplier. Only `WeightedMode`
    /// score directors call these; `UnweightedMode` directors never name them,
    /// so the unweighted methods stay the whole scoring path of every other
    /// director.
    fn constraint_weight_refs<'a>(&'a self, refs: &mut Vec<&'a ConstraintRef>);

    /// Weighted [`evaluate_all`](Self::evaluate_all): `multipliers` holds one
    /// multiplier per weight slot.
    fn evaluate_all_weighted(&self, solution: &S, multipliers: &[u32]) -> Sc;

    /// Weighted [`evaluate_each`](Self::evaluate_each): weighted scores, with each
    /// result's `weight_multiplier` set from its slot.
    fn evaluate_each_weighted<'a>(
        &'a self,
        solution: &S,
        multipliers: &[u32],
    ) -> Vec<ConstraintResult<'a, Sc>>;

    /// Weighted [`evaluate_detailed`](Self::evaluate_detailed): weighted totals and
    /// match scores, with each analysis's `weight_multiplier` set from its slot.
    fn evaluate_detailed_weighted<'a>(
        &'a self,
        solution: &S,
        multipliers: &[u32],
    ) -> Vec<ConstraintAnalysis<'a, Sc>>;

    /// Weighted [`initialize_all`](Self::initialize_all).
    fn initialize_all_weighted(&mut self, solution: &S, multipliers: &[u32]) -> Sc;

    /// Weighted [`on_insert_all`](Self::on_insert_all).
    fn on_insert_all_weighted(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multipliers: &[u32],
    ) -> Sc;

    /// Weighted [`on_retract_all`](Self::on_retract_all).
    fn on_retract_all_weighted(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multipliers: &[u32],
    ) -> Sc;
    /// Weighted `on_insert_all_overflowing`.
    #[doc(hidden)]
    #[inline]
    fn on_insert_all_weighted_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multipliers: &[u32],
    ) -> (Sc, bool) {
        (
            self.on_insert_all_weighted(solution, entity_index, descriptor_index, multipliers),
            false,
        )
    }

    /// Weighted `on_retract_all_overflowing`.
    #[doc(hidden)]
    #[inline]
    fn on_retract_all_weighted_overflowing(
        &mut self,
        solution: &S,
        entity_index: usize,
        descriptor_index: usize,
        multipliers: &[u32],
    ) -> (Sc, bool) {
        (
            self.on_retract_all_weighted(solution, entity_index, descriptor_index, multipliers),
            false,
        )
    }
}
