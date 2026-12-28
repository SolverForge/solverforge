//! Regret values, the comparisons that pick the next insertion, and the
//! candidate bookkeeping the kernel shares.

use crate::list_placement::OwnerRestriction;

use crate::list_groups::RegretValue;
use solverforge_core::score::Score;
pub(super) enum RegretEvaluation<T> {
    Complete(Option<T>),
    Interrupted,
}

pub(super) fn regret_choice_is_better<Sc: Score>(
    regret: RegretValue<Sc>,
    score: Sc,
    best_regret: RegretValue<Sc>,
    best_score: Sc,
) -> bool {
    regret
        .compare(best_regret)
        .then_with(|| score.cmp(&best_score))
        .is_gt()
}

pub(super) fn regret_choice_is_better_with_downstream<Sc: Score>(
    regret: RegretValue<Sc>,
    score: Sc,
    downstream: usize,
    best_regret: RegretValue<Sc>,
    best_score: Sc,
    best_downstream: usize,
) -> bool {
    regret
        .compare(best_regret)
        .then_with(|| score.cmp(&best_score))
        .then_with(|| downstream.cmp(&best_downstream))
        .is_gt()
}

pub(super) fn precedence_frontier_choice_is_better<Sc: Score>(
    downstream: usize,
    regret: RegretValue<Sc>,
    score: Sc,
    best_downstream: usize,
    best_regret: RegretValue<Sc>,
    best_score: Sc,
) -> bool {
    downstream > best_downstream
        || (downstream == best_downstream
            && regret_choice_is_better(regret, score, best_regret, best_score))
}

pub(super) fn source_position_by_index<E>(
    source_count: usize,
    entries: &[crate::builder::context::SourceElement<E>],
) -> Option<Vec<Option<usize>>> {
    let mut positions = vec![None; source_count];
    for (position, entry) in entries.iter().enumerate() {
        let slot = positions.get_mut(entry.source_index)?;
        if slot.replace(position).is_some() {
            return None;
        }
    }
    Some(positions)
}

pub(super) fn candidate_entities(
    restriction: OwnerRestriction,
    entity_count: usize,
) -> impl Iterator<Item = usize> {
    // Same enumeration order as OwnerRestriction::candidates; the shared
    // primitive carries the semantics.
    restriction.candidates(entity_count)
}
