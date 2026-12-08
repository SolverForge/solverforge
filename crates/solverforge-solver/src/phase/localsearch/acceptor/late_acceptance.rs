//! Late acceptance acceptor.

use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::ScoreLevel;
use solverforge_core::Score;

use super::Acceptor;
use crate::heuristic::r#move::MoveTabuSignature;

/// Late acceptance acceptor - accepts moves that improve on a historical score.
///
/// Maintains a circular buffer of recent scores and accepts moves that
/// are better than a score from N steps ago.
///
/// The buffer is filled with the initial score when the phase starts and
/// re-anchored to the best score only when a dominating level of that best
/// score changes: every hard and medium level (the hard level of a hard/soft
/// score, the hard and medium levels of a hard/medium/soft score, the hard
/// levels of a bendable score), so that entries from before a feasibility
/// change cannot admit moves that keep the new level but ruin the soft ones.
/// A score with only soft levels never re-anchors. Improvements in
/// the lowest level alone leave the buffer as it is: re-anchoring on those
/// would leave every entry equal to the best, after which only moves at
/// least as good as the best could ever be accepted and the search would
/// degrade into hill climbing.
///
/// Once a whole window of consecutive steps has ended at one score, the
/// history holds nothing but that score and the search can only walk
/// equal-score solutions. The acceptor then refuses equal moves and accepts
/// any move that keeps the hard and medium levels, so the next step takes the
/// best of them and leaves the plateau; the count restarts when a step ends at
/// another score.
pub(crate) struct LateAcceptanceAcceptor<S: PlanningSolution> {
    // Size of the late acceptance list.
    late_acceptance_size: usize,
    // Circular buffer of historical scores.
    score_history: Vec<Option<S::Score>>,
    // Current index in the buffer.
    current_index: usize,
    // Best score seen so far in this phase; the buffer is re-anchored to it
    // when one of its dominating levels changes.
    best_score: Option<S::Score>,
    // Consecutive steps that ended at the score of the step before them.
    flat_steps: usize,
}

impl<S: PlanningSolution> Debug for LateAcceptanceAcceptor<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LateAcceptanceAcceptor")
            .field("late_acceptance_size", &self.late_acceptance_size)
            .field("current_index", &self.current_index)
            .finish()
    }
}

impl<S: PlanningSolution> Clone for LateAcceptanceAcceptor<S> {
    fn clone(&self) -> Self {
        Self {
            late_acceptance_size: self.late_acceptance_size,
            score_history: self.score_history.clone(),
            current_index: self.current_index,
            best_score: self.best_score,
            flat_steps: self.flat_steps,
        }
    }
}

impl<S: PlanningSolution> LateAcceptanceAcceptor<S> {
    /// Creates a new late acceptance acceptor.
    ///
    /// # Arguments
    /// * `late_acceptance_size` - Number of historical scores to keep. Must be > 0.
    ///
    /// # Panics
    ///
    /// Panics if `late_acceptance_size` is 0.
    pub(crate) fn new(late_acceptance_size: usize) -> Self {
        assert!(
            late_acceptance_size > 0,
            "late_acceptance_size must be > 0, got 0"
        );
        Self {
            late_acceptance_size,
            score_history: vec![None; late_acceptance_size],
            current_index: 0,
            best_score: None,
            flat_steps: 0,
        }
    }
}

impl<S: PlanningSolution> Default for LateAcceptanceAcceptor<S> {
    fn default() -> Self {
        Self::new(400)
    }
}

impl<S: PlanningSolution> Acceptor<S> for LateAcceptanceAcceptor<S> {
    fn is_accepted(
        &mut self,
        last_step_score: &S::Score,
        move_score: &S::Score,
        _move_signature: Option<&MoveTabuSignature>,
    ) -> bool {
        // Always accept improving or equal moves
        if self.flat_steps >= self.late_acceptance_size {
            return move_score != last_step_score
                && !dominating_levels_worse(last_step_score, move_score);
        }
        if move_score >= last_step_score {
            return true;
        }

        // Accept if better than the late score
        if let Some(late_score) = &self.score_history[self.current_index] {
            move_score >= late_score
        } else {
            // No history yet, accept
            true
        }
    }

    fn phase_started(&mut self, initial_score: &S::Score) {
        // Initialize history with the initial score
        self.score_history.fill(Some(*initial_score));
        self.current_index = 0;
        self.best_score = Some(*initial_score);
        self.flat_steps = 0;
    }

    fn step_ended(
        &mut self,
        step_score: &S::Score,
        _accepted_move_signature: Option<MoveTabuSignature>,
    ) {
        let previous =
            (self.current_index + self.late_acceptance_size - 1) % self.late_acceptance_size;
        if self.score_history[previous] == Some(*step_score) {
            self.flat_steps += 1;
        } else {
            self.flat_steps = 0;
        }
        // Record the step score in the history
        self.score_history[self.current_index] = Some(*step_score);
        self.current_index = (self.current_index + 1) % self.late_acceptance_size;

        // Re-anchor the window only when a dominating level of the best score
        // changes; see the type documentation for why lowest-level
        // improvements must leave the history alone.
        let re_anchor = match self.best_score {
            Some(best) if step_score > &best => dominating_level_changed(&best, step_score),
            Some(_) => false,
            None => true,
        };
        if self.best_score.is_none_or(|best| step_score > &best) {
            self.best_score = Some(*step_score);
        }
        if re_anchor {
            self.score_history.fill(Some(*step_score));
        }
    }
}

/// Whether any hard or medium level differs between two scores.
fn dominating_level_changed<Sc: Score>(previous: &Sc, next: &Sc) -> bool {
    (0..Sc::levels_count()).any(|level| {
        Sc::level_label(level) != ScoreLevel::Soft
            && previous.level_number(level) != next.level_number(level)
    })
}

/// Whether `next` is worse than `previous` on its hard and medium levels.
fn dominating_levels_worse<Sc: Score>(previous: &Sc, next: &Sc) -> bool {
    for level in 0..Sc::levels_count() {
        if Sc::level_label(level) == ScoreLevel::Soft {
            continue;
        }
        let (before, after) = (previous.level_number(level), next.level_number(level));
        if after != before {
            return after < before;
        }
    }
    false
}
