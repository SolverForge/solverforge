use super::*;

/// The first legal endpoint consumes the outer score. Only subsequent
/// endpoints spend the inner allowance, including on interrupted trials.
pub(crate) fn cursor_trial<S, D, M, C, Resources, F: Fn() -> bool>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference: S::Score,
    budget: &mut RepairBudget<'_, F>,
) -> TrialOutcome<S::Score>
where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    let candidate = match mov {
        MoveCandidateRef::Borrowed(m) if C::is_interval(m) => *m,
        _ => {
            return checked_trial(
                mov,
                director,
                reference,
                C::trial_doable,
                C::trial,
                C::undo_trial,
                budget,
            )
        }
    };
    // The transaction checks pins in order: a pinned suffix cannot invalidate
    // a shorter, independently legal exchange.
    if budget.limit == Some(0) {
        return TrialOutcome::Interrupted {
            scored: false,
            applied: false,
        };
    }
    budget.limit = budget.limit.map(|n| n - 1);
    let result = C::trial_interval(candidate, director, budget);
    if budget.interrupted {
        return TrialOutcome::Interrupted {
            scored: budget.record.scalar_scored,
            applied: budget.record.edits != 0,
        };
    }
    if let Some((score, end)) = result {
        budget.record.scalar_end = Some(end);
        TrialOutcome::Scored(score)
    } else {
        TrialOutcome::NotDoable(Discard::BeforeApply)
    }
}
