//! Move trait definition.

use std::borrow::Cow;
use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::MoveTabuSignature;
use crate::stats::CandidateTraceIdentity;

/// One entity variable a move changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveAffectedEntity<'a> {
    /// Entity descriptor index.
    pub descriptor_index: usize,
    /// Entity index within that descriptor.
    pub entity_index: usize,
    /// Name of the changed variable.
    pub variable_name: &'a str,
}

/// A move that modifies one or more planning variables.
///
/// Moves are fully monomorphized for maximum performance - no boxing, no virtual dispatch.
/// Undo is handled by move-owned typed data, not boxed director callbacks.
///
/// # Type Parameters
/// * `S` - The planning solution type
///
/// # Implementation Notes
/// - Moves should be lightweight
/// - Moves are NEVER cloned - ownership transfers via arena indices
/// - Methods are generic over D to allow use with concrete directors
pub trait Move<S: PlanningSolution>: Send + Sync + Debug {
    /// Data needed to undo the move.
    type Undo: Send;

    /// Returns true if this move can be executed in the current state.
    ///
    /// A move is not doable if:
    /// - The source value equals the destination value (no change)
    /// - The move's own structural and value-domain rules reject it
    /// - The move would violate hard constraints that can be detected early
    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool;

    /// Executes this move, modifying the working solution.
    ///
    /// This method modifies the planning variables through the score director.
    /// Returns concrete undo data that can be passed back to `undo_move`.
    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo;

    /// Reverts a move applied by [`Self::do_move`] using its undo data.
    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo);

    /// Doability check that may run an explicit working preview on the LIVE
    /// director.
    ///
    /// Default: identical to `is_doable` with the director reborrowed shared.
    /// Sequential/compound families override this where their later legs read
    /// the earlier legs' effects; the phase trial path calls THIS variant so the
    /// preview mutation is owned by the phase-level orchestration instead of a
    /// clone-out substitute director.
    fn is_doable_with_working_preview<D: Director<S>>(&self, score_director: &mut D) -> bool {
        self.is_doable(score_director)
    }

    /// Entity descriptor index of the move's variable.
    fn descriptor_index(&self) -> usize;

    /// Indexes of the entities the move changes.
    fn entity_indices(&self) -> &[usize];

    /// Name of the move's variable.
    fn variable_name(&self) -> &str;

    /// Move-kind label used in telemetry; `move` by default.
    fn telemetry_label(&self) -> &'static str {
        "move"
    }

    /// Whether the move is rejected unless it improves the hard score.
    fn requires_hard_improvement(&self) -> bool {
        false
    }

    /// Whether the move is rejected unless it improves the score.
    fn requires_score_improvement(&self) -> bool {
        false
    }

    /// Whether the application that returned `undo` left the working
    /// solution exactly as it found it. Local search treats such a trial as
    /// not doable: it is not a candidate, whatever its score. Only moves whose
    /// outcome is decided while they are applied, such as ruin-and-recreate,
    /// can answer `true`; every other move keeps the default `false`.
    fn left_solution_unchanged(&self, _undo: &Self::Undo) -> bool {
        false
    }

    /// Whether the application that returned `undo` did nothing but reverse
    /// whole lists: every list it changed now holds its previous elements in
    /// reverse order. Read from the working solution after the move, before
    /// its undo. Local search treats such a trial as not doable when it
    /// leaves the score unchanged: the score does not tell the direction of
    /// those lists apart, so the step reaches no solution it can distinguish.
    /// Whole-list reversal and list ruin-and-recreate answer it; every other
    /// move keeps the default `false`.
    fn left_lists_reversed<D: Director<S>>(&self, _undo: &Self::Undo, _score_director: &D) -> bool {
        false
    }

    /// This move's tabu signature. Moves that own a prebuilt signature
    /// (static compositions) lend it as `Cow::Borrowed`; moves that derive one
    /// from the working solution return `Cow::Owned`. Wrappers forward this
    /// method, so a borrowed signature survives every layer of wrapping.
    fn tabu_signature<D: Director<S>>(&self, score_director: &D) -> Cow<'_, MoveTabuSignature>;

    /// Returns the canonical identity used by opt-in candidate-pull tracing.
    ///
    /// Returns an explicit logical-coordinate identity for candidate tracing.
    ///
    /// This intentionally does *not* derive from tabu metadata: tabu keys may
    /// contain representation-specific hashes. A move family that has not
    /// supplied a cross-representation coordinate grammar returns `None`, and
    /// the resulting trace is explicitly non-qualifying rather than faking a
    /// comparable key.
    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        None
    }

    /// Visits every entity this move changes, passing a concrete visitor by
    /// value. `V` stays monomorphized end to end: no `dyn` dispatch, no
    /// intermediate collection, every affected entity reported exactly once
    /// in the move's own canonical order.
    fn for_each_affected_entity<V: FnMut(MoveAffectedEntity<'_>)>(&self, visitor: &mut V) {
        let descriptor_index = self.descriptor_index();
        let variable_name = self.variable_name();
        for &entity_index in self.entity_indices() {
            visitor(MoveAffectedEntity {
                descriptor_index,
                entity_index,
                variable_name,
            });
        }
    }
}
