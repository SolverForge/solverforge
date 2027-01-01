//! A trial borrows cursor storage only until the next mutation. The selected
//! move can instead live for the whole step, including replica replay.
use super::*;
use crate::builder::selector::types::{CompositionView, Resolved, SequentialMoveCarrier};

/// A resource cursor's short-lived execution view, independent of winner storage.
pub trait TrialView<'v, S: PlanningSolution, M: Move<S> + 'v>: Move<S> {
    /// Borrows an interval winner after its endpoint has been resolved.
    fn from_winner(mov: &'v M) -> Self;
    /// Extracts the stored leaf of a flat selector, before composition.
    fn into_leaf(self) -> &'v M;
    /// The only leaf allowed to perform a variable-cost repair.
    fn terminal(&self) -> &M;
    /// Recreates the preview required by the terminal repair on a replica.
    fn apply_prefix<D: Director<S>>(&self, director: &mut D);
    /// Trials the candidate and restores the director before returning.
    fn evaluate<D: Director<S>, C: ResourceMoveCursor<S, M, R>, R, F: Fn() -> bool>(
        &self,
        director: &mut D,
        reference: S::Score,
        budget: &mut RepairBudget<'_, F>,
    ) -> TrialOutcome<S::Score>;
}

impl<'v, S: PlanningSolution, M: Move<S>> TrialView<'v, S, M> for &'v M {
    fn from_winner(mov: &'v M) -> Self {
        mov
    }

    fn into_leaf(self) -> &'v M {
        self
    }

    fn terminal(&self) -> &M {
        self
    }

    fn apply_prefix<D: Director<S>>(&self, _: &mut D) {}

    #[inline]
    fn evaluate<D: Director<S>, C: ResourceMoveCursor<S, M, R>, R, F: Fn() -> bool>(
        &self,
        director: &mut D,
        reference: S::Score,
        budget: &mut RepairBudget<'_, F>,
    ) -> TrialOutcome<S::Score> {
        interval::leaf_trial::<S, D, M, C, R, F>(self, director, reference, budget)
    }
}

impl<'v, S: PlanningSolution, M: Move<S> + 'v> TrialView<'v, S, M> for MoveCandidateRef<'v, S, M> {
    fn from_winner(mov: &'v M) -> Self {
        Self::Borrowed(mov)
    }

    fn into_leaf(self) -> &'v M {
        match self {
            Self::Borrowed(mov) => mov,
            Self::Sequential(_) => unreachable!("flat selector returned a product"),
        }
    }

    fn terminal(&self) -> &M {
        match self {
            Self::Borrowed(mov) => mov,
            Self::Sequential(pair) => pair.second(),
        }
    }

    fn apply_prefix<D: Director<S>>(&self, director: &mut D) {
        if let Self::Sequential(pair) = self {
            pair.first().do_move(director);
        }
    }

    fn evaluate<D: Director<S>, C: ResourceMoveCursor<S, M, R>, R, F: Fn() -> bool>(
        &self,
        director: &mut D,
        reference: S::Score,
        budget: &mut RepairBudget<'_, F>,
    ) -> TrialOutcome<S::Score> {
        match self {
            Self::Borrowed(mov) => {
                interval::leaf_trial::<S, D, M, C, R, F>(mov, director, reference, budget)
            }
            Self::Sequential(pair) => sequential::sequential_trial(
                pair,
                director,
                reference,
                C::trial_doable,
                C::trial,
                C::undo_trial,
                budget,
            ),
        }
    }
}

impl<'v, S: PlanningSolution, M: SequentialMoveCarrier<S> + 'v> TrialView<'v, S, M>
    for CompositionView<'v, S, M>
{
    fn from_winner(mov: &'v M) -> Self {
        Self::Borrowed(Resolved::Direct(mov))
    }

    fn into_leaf(self) -> &'v M {
        match self {
            Self::Borrowed(mov) => mov.direct(),
            Self::Sequential(_) => unreachable!("flat selector returned a product"),
        }
    }

    fn terminal(&self) -> &M {
        match self {
            Self::Borrowed(mov) => mov.direct(),
            Self::Sequential(pair) => pair.second(),
        }
    }

    fn apply_prefix<D: Director<S>>(&self, director: &mut D) {
        if let Self::Sequential(pair) = self {
            pair.apply_before_last(director);
        }
    }

    fn evaluate<D: Director<S>, C: ResourceMoveCursor<S, M, R>, R, F: Fn() -> bool>(
        &self,
        director: &mut D,
        reference: S::Score,
        budget: &mut RepairBudget<'_, F>,
    ) -> TrialOutcome<S::Score> {
        match self {
            Self::Borrowed(mov) => {
                interval::leaf_trial::<S, D, M, C, R, F>(mov.direct(), director, reference, budget)
            }
            Self::Sequential(pair) => sequential::sequential_trial(
                pair,
                director,
                reference,
                Resolved::check,
                Resolved::trial,
                Resolved::rollback,
                budget,
            ),
        }
    }
}
