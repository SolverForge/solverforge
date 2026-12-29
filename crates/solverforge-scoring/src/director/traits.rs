//! Score director trait definition.

use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::ConstraintRef;

use crate::api::constraint_set::{ConstraintMetadata, EditCoupling, ListField};

/// Forward timing of an initialized acyclic precedence graph, indexed by node.
/// Verify durations and edges against the selector's model before reuse.
#[derive(Debug)]
pub struct PrecedenceTiming<'a> {
    /// Processing time for each node.
    pub durations: &'a [i64],
    /// Directed successor lists, including both fixed and list edges.
    pub successors: &'a [Vec<usize>],
    /// Earliest start of each node.
    pub earliest: &'a [i64],
    /// Latest finish over all nodes.
    pub makespan: i64,
}

/// Replacement of a contiguous range in a single list owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListSplice {
    /// Entity index within the list descriptor.
    pub owner: usize,
    /// First replaced position in the original list, before any edits.
    pub start: usize,
    /// Number of original positions removed at this cut.
    pub removed: usize,
    /// Number of final positions replacing the removed range.
    pub inserted: usize,
}

/// One source point in a penalized group. Membership is not individual blame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceMember {
    /// Offset of the first member of this group in the current query buffer only.
    pub group_start: usize,
    /// Source index local to the queried descriptor.
    pub row: usize,
    /// Consecutive point captured by the collector on insertion.
    pub point: i64,
}

/// Snapshot of the director's committed score state.
///
/// Construction and local-search trial evaluation use this to restore the
/// wrapped director after speculative scoring.
#[derive(Debug, PartialEq, Eq)]
pub struct DirectorScoreState<Sc> {
    /// The score stored on the working solution.
    pub solution_score: Option<Sc>,
    /// The director's cached committed score, `None` before initialization.
    pub committed_score: Option<Sc>,
    /// Whether incremental state was initialized.
    pub initialized: bool,
}

/// The score director manages solution state and score calculation.
///
/// It is responsible for:
/// - Maintaining the working solution
/// - Calculating scores (incrementally when possible)
/// - Notifying about variable changes for incremental updates
/// - Providing access to solution metadata via descriptors
pub trait Director<S: PlanningSolution>: Send {
    /// Replace `rows` with sorted, unique source indices directly penalized in the
    /// current working solution. Call at a committed boundary for search guidance.
    /// `subset` restricts the query to those source indices; `None` checks all.
    /// Returns source rows inspected; unsupported evidence is omitted. Before
    /// initialization and after reset, the result is empty until scoring resumes.
    fn penalized_rows(
        &self,
        descriptor: usize,
        subset: Option<&[usize]>,
        rows: &mut Vec<usize>,
    ) -> usize {
        let _ = (descriptor, subset);
        rows.clear();
        0
    }

    /// Borrow the first available acyclic timing for this list descriptor.
    fn precedence_timing(&self, _descriptor: usize) -> Option<crate::PrecedenceTiming<'_>> {
        None
    }

    /// Replace the buffer with complete penalized sequence groups in the initialized
    /// solution. Returns the number of group and input rows inspected.
    fn penalized_sequences(
        &self,
        descriptor: usize,
        members: &mut Vec<crate::SequenceMember>,
    ) -> usize {
        let _ = descriptor;
        members.clear();
        0
    }

    /// Returns a reference to the working solution.
    fn working_solution(&self) -> &S;

    /// Returns a mutable reference to the working solution.
    fn working_solution_mut(&mut self) -> &mut S;

    /// Calculates and returns the current score.
    fn calculate_score(&mut self) -> S::Score;

    /// Calculates the current score from scratch without mutating the committed score state.
    fn fresh_score(&self) -> Option<S::Score> {
        None
    }

    /// Turns score assertion on or off: while on, every [`Self::calculate_score`]
    /// panics when the score differs from [`Self::fresh_score`]. A director
    /// without a fresh calculation (`fresh_score` returns `None`) has nothing
    /// to compare against, so the default does nothing.
    fn set_score_assertion(&mut self, enabled: bool) {
        let _ = enabled;
    }

    /// Returns the solution descriptor for this solution type.
    fn solution_descriptor(&self) -> &SolutionDescriptor;

    /// Clones the working solution.
    fn clone_working_solution(&self) -> S;

    /// Called before a planning variable is changed.
    fn before_variable_changed(&mut self, descriptor_index: usize, entity_index: usize);

    /// Called after a planning variable is changed.
    fn after_variable_changed(&mut self, descriptor_index: usize, entity_index: usize);

    /// Closes one simultaneous list mutation after all writes. Call
    /// `before_variable_changed` once for each owner before the first write.
    /// Group splices by owner in notification order, with disjoint cuts in
    /// increasing original position order. Include every changed position.
    /// For changes without exact coordinates use `after_variable_changed`.
    fn after_list_splices(&mut self, descriptor: usize, splices: &[ListSplice]) {
        for group in splices.chunk_by(|a, b| a.owner == b.owner) {
            self.after_variable_changed(descriptor, group[0].owner);
        }
    }

    /// Returns the number of entities for a given descriptor index.
    fn entity_count(&self, descriptor_index: usize) -> Option<usize>;

    /// Returns the total number of entities across all collections.
    fn total_entity_count(&self) -> Option<usize>;

    /// Returns immutable scoring-constraint metadata known to this director.
    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>>;

    /// Returns whether a known constraint is hard.
    fn constraint_is_hard(&self, constraint_ref: &ConstraintRef) -> Option<bool> {
        let metadata = self.constraint_metadata();
        metadata
            .iter()
            .find(|metadata| metadata.constraint_ref == constraint_ref)
            .map(|metadata| metadata.is_hard)
    }

    /// Returns true if this score director supports incremental scoring.
    fn is_incremental(&self) -> bool {
        false
    }

    /// How the score couples list edits to different entities of the entity
    /// class `descriptor_index`, whose planning lists `list` reads, on the
    /// current working solution. Read on cold paths only; the default,
    /// [`EditCoupling::Coupled`], is correct for every director.
    fn edit_coupling(&self, descriptor_index: usize, list: ListField<S>) -> EditCoupling {
        let _ = (descriptor_index, list);
        EditCoupling::Coupled
    }

    /// Snapshots the committed score state so speculative evaluation can roll
    /// back exactly.
    fn snapshot_score_state(&self) -> DirectorScoreState<S::Score> {
        let solution_score = self.working_solution().score();
        DirectorScoreState {
            solution_score,
            committed_score: solution_score,
            initialized: solution_score.is_some(),
        }
    }

    /// Restores a previously snapshotted committed score state.
    fn restore_score_state(&mut self, state: DirectorScoreState<S::Score>) {
        self.working_solution_mut().set_score(state.solution_score);
    }

    /// Discards incremental score state after the working solution was
    /// rewritten outside the variable-change protocol. The next
    /// `calculate_score` reinitializes from the rewritten solution.
    fn reset(&mut self) {}

    /// Builds an independent evaluator replica: an owned copy of the working
    /// solution with freshly initialized incremental constraint state.
    ///
    /// Returns `None` when this director cannot construct one.
    fn fork_replica(&self) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }

    /// Builds an independent director of the same kind over `solution`, for
    /// solving a sub-problem such as one partition of partitioned search. Its
    /// incremental state is uninitialized until its first score calculation.
    ///
    /// Returns `None` when this director cannot construct one.
    fn fork_for_solution(&self, _solution: S) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }
}
