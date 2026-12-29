use crate::heuristic::r#move::list_kernel::RepairBudget;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::MoveCandidateRef;
use crate::phase::localsearch::evaluation::TrialOutcome;

use super::pool::{EvaluatorPool, TrialOutputs};

/// Runs the trial for every candidate in the window. One fork-join splits the
/// work: the main director drains slots on the coordinator thread while the
/// replicas drain theirs through a parallel iterator. Fork-join jobs live on the
/// stack, so dispatch allocates nothing. Slots are handed out through one atomic
/// counter, and results land at their slot index, so which evaluator ran a slot
/// never affects the outcome.
pub(crate) fn evaluate_window<S, D, M, F: Fn() -> bool + Sync>(
    stop: &F,
    reference_score: S::Score,
    candidates: &[MoveCandidateRef<'_, S, M>],
    main_director: &mut D,
    evaluators: &mut EvaluatorPool<S, D, M>,
    results: &mut super::pool::WindowResults<S::Score>,
    apply: impl Fn(
            &MoveCandidateRef<'_, S, M>,
            &mut D,
            S::Score,
            &mut RepairBudget<'_, F>,
        ) -> TrialOutcome<S::Score>
        + Sync,
) where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
{
    let next = AtomicUsize::new(0);
    let (main_outputs, replicas) = evaluators.parts_mut();
    main_outputs.clear();
    rayon::join(
        || {
            drain_window(
                stop,
                reference_score,
                candidates,
                &apply,
                &next,
                main_director,
                main_outputs,
            )
        },
        || {
            replicas.par_iter_mut().for_each(|replica| {
                replica.outputs.clear();
                drain_window(
                    stop,
                    reference_score,
                    candidates,
                    &apply,
                    &next,
                    &mut replica.director,
                    &mut replica.outputs,
                );
            })
        },
    );
    results.clear();
    results.resize_with(candidates.len(), || None);
    for (index, outcome, elapsed, record) in main_outputs.drain(..) {
        results[index] = Some((outcome, elapsed, record));
    }
    for replica in replicas.iter_mut() {
        for (index, outcome, elapsed, record) in replica.outputs.drain(..) {
            results[index] = Some((outcome, elapsed, record));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn drain_window<S, D, M, F: Fn() -> bool + Sync>(
    stop: &F,
    reference_score: S::Score,
    candidates: &[MoveCandidateRef<'_, S, M>],
    apply: &(impl Fn(
        &MoveCandidateRef<'_, S, M>,
        &mut D,
        S::Score,
        &mut RepairBudget<'_, F>,
    ) -> TrialOutcome<S::Score>
          + Sync),
    next: &AtomicUsize,
    director: &mut D,
    outputs: &mut TrialOutputs<S::Score>,
) where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
{
    loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(candidate) = candidates.get(index) else {
            break;
        };
        let started = Instant::now();
        let mut budget = RepairBudget::new(stop, None);
        let outcome = apply(candidate, director, reference_score, &mut budget);
        outputs.push((index, outcome, started.elapsed(), budget.record));
        #[cfg(test)]
        AFTER_OUTPUT.with(|hook| {
            if let Some(done) = hook.take() {
                done(index);
            }
        });
    }
}
// A test director can signal its peer only after trial rollback and publication.
#[cfg(test)]
std::thread_local! {
    pub(crate) static AFTER_OUTPUT: std::cell::Cell<Option<fn(usize)>> = const { std::cell::Cell::new(None) };
}
