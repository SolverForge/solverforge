use super::*;
use crate::builder::selector::types::SequentialMoveCarrier;
use crate::heuristic::r#move::composite::{with_applied_preview, ProductView};
use crate::heuristic::r#move::SequentialCompositeMoveRef;

pub(in crate::phase::localsearch) trait SequentialView<S: PlanningSolution, D: Director<S>> {
    type Leaf: Move<S>;
    type SideUndo;

    fn changes_pinned(&self, director: &D) -> bool;
    fn many(&self, side: usize) -> bool;
    fn check_side_with(
        &self,
        side: usize,
        director: &mut D,
        check: impl FnMut(&Self::Leaf, &mut D) -> bool,
    ) -> bool;
    fn apply_side(
        &self,
        side: usize,
        director: &mut D,
        apply: impl FnMut(&Self::Leaf, &mut D) -> Option<<Self::Leaf as Move<S>>::Undo>,
    ) -> Self::SideUndo;
    fn undo_side(
        &self,
        side: usize,
        director: &mut D,
        undo: Self::SideUndo,
        last: impl FnOnce(&Self::Leaf, &mut D, <Self::Leaf as Move<S>>::Undo),
    );
    fn unchanged(&self, left: &Self::SideUndo, right: &Self::SideUndo) -> bool;
    fn reversed(&self, left: &Self::SideUndo, right: &Self::SideUndo, director: &D) -> bool;
}

impl<S: PlanningSolution, D: Director<S>, M: Move<S>> SequentialView<S, D>
    for SequentialCompositeMoveRef<'_, S, M>
{
    type Leaf = M;
    type SideUndo = M::Undo;

    fn changes_pinned(&self, director: &D) -> bool {
        move_changes_pinned(self, director)
    }

    fn many(&self, _: usize) -> bool {
        false
    }

    fn check_side_with(
        &self,
        side: usize,
        director: &mut D,
        mut check: impl FnMut(&M, &mut D) -> bool,
    ) -> bool {
        check([self.first(), self.second()][side], director)
    }

    fn apply_side(
        &self,
        side: usize,
        director: &mut D,
        mut apply: impl FnMut(&M, &mut D) -> Option<M::Undo>,
    ) -> M::Undo {
        apply([self.first(), self.second()][side], director).expect("single leaf trial")
    }

    fn undo_side(
        &self,
        side: usize,
        director: &mut D,
        undo: M::Undo,
        last: impl FnOnce(&M, &mut D, M::Undo),
    ) {
        last([self.first(), self.second()][side], director, undo)
    }

    fn unchanged(&self, left: &M::Undo, right: &M::Undo) -> bool {
        self.first().left_solution_unchanged(left) && self.second().left_solution_unchanged(right)
    }

    fn reversed(&self, left: &M::Undo, right: &M::Undo, director: &D) -> bool {
        self.first().left_lists_reversed(left, director)
            && self.second().left_lists_reversed(right, director)
    }
}

impl<'v, S: PlanningSolution, D: Director<S>, M: SequentialMoveCarrier<S>> SequentialView<S, D>
    for ProductView<'v, S, M>
{
    type Leaf = crate::builder::selector::types::Resolved<'v, S, M>;
    type SideUndo = M::Undo;

    fn changes_pinned(&self, director: &D) -> bool {
        move_changes_pinned(self, director)
    }

    fn many(&self, side: usize) -> bool {
        self.many(side)
    }

    fn check_side_with(
        &self,
        side: usize,
        director: &mut D,
        check: impl FnMut(&Self::Leaf, &mut D) -> bool,
    ) -> bool {
        self.check_side_with(side, director, check)
    }

    fn apply_side(
        &self,
        side: usize,
        director: &mut D,
        apply: impl FnMut(&Self::Leaf, &mut D) -> Option<M::Undo>,
    ) -> M::Undo {
        self.apply_side(side, director, apply)
    }

    fn undo_side(
        &self,
        side: usize,
        director: &mut D,
        undo: M::Undo,
        last: impl FnOnce(&Self::Leaf, &mut D, M::Undo),
    ) {
        self.undo_side(side, director, undo, last)
    }

    fn unchanged(&self, left: &M::Undo, right: &M::Undo) -> bool {
        !self.is_nested()
            && self.first().left_solution_unchanged(left)
            && self.second().left_solution_unchanged(right)
    }

    fn reversed(&self, left: &M::Undo, right: &M::Undo, director: &D) -> bool {
        !self.is_nested()
            && self.first().left_lists_reversed(left, director)
            && self.second().left_lists_reversed(right, director)
    }
}

#[inline]
pub(in crate::phase::localsearch) fn sequential_trial<S, D, M, F>(
    pair: &impl SequentialView<S, D, Leaf = M>,
    director: &mut D,
    reference: S::Score,
    check: impl Fn(&M, &mut D, &mut RepairBudget<'_, F>) -> bool,
    apply: impl Fn(&M, &mut D, &mut RepairBudget<'_, F>) -> M::Undo,
    rollback: impl FnOnce(&M, &mut D, M::Undo, &mut Option<RuinUndo>),
    budget: &mut RepairBudget<'_, F>,
) -> TrialOutcome<S::Score>
where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
    F: Fn() -> bool,
{
    let stop = budget.stop;
    if pair.changes_pinned(director)
        || !pair.check_side_with(0, director, |m, d| check(m, d, budget))
    {
        if budget.interrupted {
            return TrialOutcome::Interrupted {
                scored: false,
                applied: false,
            };
        }
        return TrialOutcome::NotDoable(Discard::BeforeApply);
    }
    if stop() {
        return TrialOutcome::Interrupted {
            scored: false,
            applied: false,
        };
    }
    let root = director.snapshot_score_state();
    let undo = pair.apply_side(0, director, |m, d| {
        (!pair.many(0) || (!budget.interrupted && budget.poll())).then(|| apply(m, d, budget))
    });
    let result = with_applied_preview(
        director,
        root,
        |d, u| pair.undo_side(0, d, u, |m, d, u| m.undo_move(d, u)),
        undo,
        |d, left| {
            if budget.interrupted || stop() {
                return TrialOutcome::Interrupted {
                    scored: false,
                    applied: true,
                };
            }
            if !pair.check_side_with(1, d, |m, d| check(m, d, budget)) {
                if budget.interrupted {
                    return TrialOutcome::Interrupted {
                        scored: false,
                        applied: true,
                    };
                }
                return TrialOutcome::NotDoable(Discard::Unchanged);
            }
            let parent = d.snapshot_score_state();
            let undo = pair.apply_side(1, d, |m, d| {
                (!pair.many(1) || (!budget.interrupted && budget.poll()))
                    .then(|| apply(m, d, budget))
            });
            with_applied_preview(
                d,
                parent,
                |d, u| {
                    pair.undo_side(1, d, u, |m, d, u| {
                        rollback(m, d, u, &mut budget.record.placements)
                    })
                },
                undo,
                |d, right| {
                    if budget.interrupted || stop() {
                        return TrialOutcome::Interrupted {
                            scored: false,
                            applied: true,
                        };
                    }
                    if budget.incomplete || pair.unchanged(left, right) {
                        return TrialOutcome::NotDoable(Discard::Unchanged);
                    }
                    if budget.limit == Some(budget.record.scores) {
                        budget.interrupted = true;
                        return TrialOutcome::Interrupted {
                            scored: false,
                            applied: true,
                        };
                    }
                    let score = d.calculate_score();
                    if stop() {
                        return TrialOutcome::Interrupted {
                            scored: true,
                            applied: true,
                        };
                    }
                    if score == reference && pair.reversed(left, right, d) {
                        TrialOutcome::NotDoable(Discard::Reversal)
                    } else {
                        TrialOutcome::Scored(score)
                    }
                },
            )
        },
    );
    if !matches!(result, TrialOutcome::Interrupted { .. }) && stop() {
        TrialOutcome::Interrupted {
            scored: result.calculated_score(),
            applied: true,
        }
    } else {
        result
    }
}
