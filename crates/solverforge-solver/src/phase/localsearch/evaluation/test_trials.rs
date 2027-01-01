use super::*;
/// A Cartesian trial validates the right child against the live left edit.
/// Do not apply the left twice, or poll while unwinding a partial pair.
#[inline]
pub(crate) fn controlled_trial<S: PlanningSolution, D: Director<S>, M: Move<S>>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference: S::Score,
    stop: &impl Fn() -> bool,
) -> TrialOutcome<S::Score> {
    recorded_trial(
        mov,
        director,
        reference,
        |m, d, _| m.do_move(d),
        |m, d, u, _| m.undo_move(d, u),
        &mut RepairBudget::new(stop, None),
    )
}

#[inline]
pub(crate) fn recorded_trial<S: PlanningSolution, D: Director<S>, M: Move<S>, F: Fn() -> bool>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference: S::Score,
    apply: impl Fn(&M, &mut D, &mut RepairBudget<'_, F>) -> M::Undo,
    rollback: impl FnOnce(&M, &mut D, M::Undo, &mut Option<RuinUndo>),
    budget: &mut RepairBudget<'_, F>,
) -> TrialOutcome<S::Score> {
    checked_trial(
        mov,
        director,
        reference,
        |m, d, _| m.is_doable_with_working_preview(d),
        apply,
        rollback,
        budget,
    )
}
/// Runs the trial transaction on `director`: the pinned/doable check, then
/// apply, score, undo and restore. A trial that left the solution unchanged
/// is not doable and is not scored. Touches nothing but the director, so it
/// can run on an evaluator replica.
#[inline]
pub(crate) fn run_trial<S: PlanningSolution, D: Director<S>, M: Move<S>>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference: S::Score,
) -> TrialOutcome<S::Score> {
    single_trial(
        mov,
        director,
        reference,
        |m, d, _| m.is_doable_with_working_preview(d),
        |m, d, _| m.do_move(d),
        |m, d, u, _| m.undo_move(d, u),
        &mut RepairBudget::new(&|| false, None),
    )
}
