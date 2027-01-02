//! Canonical source-indexed cheapest-insertion enumeration.

use std::cell::Cell;
use std::cmp::Reverse;

use super::super::order::{ordered_elements, Pending};
use solverforge_core::domain::PlanningSolution;

use super::super::ScoredListConstructionAccess;
use crate::builder::context::RuntimeListSourceIndex;
use crate::list_placement::CandidateEntityIter;
use crate::phase::control::{sort_observed, GENERATION_POLL_INTERVAL};
use crate::stats::CandidateTraceSource;

/// One source-ordered scored insertion trial from the canonical kernel.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CheapestInsertionTrial {
    pub(crate) source: CandidateTraceSource,
    pub(crate) candidate_index: usize,
    pub(crate) element_source_index: usize,
    pub(crate) entity_index: usize,
    pub(crate) insertion_index: usize,
}

/// Execution boundary for the one cheapest-insertion enumeration kernel.
///
/// Live phases and detached previews can publish different lifecycle events,
/// but both receive the same frozen source order and candidate sequence.
pub(crate) trait CheapestInsertionObserver<S, A>
where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
{
    type Trial: Copy;

    fn solution(&self) -> &S;
    fn owner_is_pinned(&self, descriptor_index: usize, entity_index: usize) -> bool;
    fn setup_should_stop(&self) -> bool;
    fn should_interrupt_construction(&mut self) -> bool;
    // Spending the last move permits a commit; explicit cancellation does not.
    fn cancel_before_commit(&mut self) -> bool {
        false
    }
    /// Evaluates one insertion trial by transferring the element in and
    /// receiving the removed element back: the caller keeps cycling the same
    /// owned element across trials without re-cloning it.
    fn evaluate_insertion(
        &mut self,
        access: &A,
        element: A::Element,
        trial: CheapestInsertionTrial,
    ) -> (Option<S::Score>, Option<Self::Trial>, A::Element);
    fn discard_trial(&mut self, trial: Self::Trial);
    fn select_trial(&mut self, trial: Self::Trial);
    fn commit_insertion(
        &mut self,
        access: &A,
        element: A::Element,
        entity_index: usize,
        insertion_index: usize,
        score: S::Score,
        trial: Option<Self::Trial>,
    );
    fn finish_construction(&mut self);
    fn finish_without_work(&mut self);
}

/// Runs the one canonical cheapest-insertion candidate loop.
pub(crate) fn run_cheapest<S, A, O>(
    access: &A,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    bound_unassigned: &[usize],
    observer: &mut O,
) where
    S: PlanningSolution,
    S::Score: Copy + Ord,
    A: ScoredListConstructionAccess<S>,
    O: CheapestInsertionObserver<S, A>,
{
    let entity_count = access.entity_count(observer.solution());
    if bound_unassigned.is_empty() || entity_count == 0 {
        observer.finish_without_work();
        return;
    }
    let Some(elements) = ordered_elements(
        source_index.entries(bound_unassigned),
        |element| access.construction_order_key(observer.solution(), element),
        || observer.setup_should_stop(),
    )
    .and_then(|elements| {
        // Missing precedence data permits ordinary order; a stop does not.
        let interrupted = Cell::new(false);
        let downstream = super::super::graph::ranked_durations(
            access,
            observer.solution(),
            source_index,
            &elements,
            || {
                interrupted.set(observer.setup_should_stop());
                interrupted.get()
            },
        );
        match downstream {
            Some(durations) => {
                rank_downstream(&elements, &durations, || observer.setup_should_stop())
            }
            None if interrupted.get() => None,
            None => Some(elements),
        }
    }) else {
        observer.should_interrupt_construction();
        observer.finish_construction();
        return;
    };

    let mut pending = Pending::new(elements.into_iter());
    'elements: while let Some(source) = pending.next() {
        if observer.should_interrupt_construction() {
            break;
        }
        let mut best = None;
        let entities = legal_entities(
            access,
            observer.solution(),
            source_index.element(source),
            entity_count,
        );
        let mut element = source_index.take(source);
        for (offset, entity_index) in entities.enumerate() {
            if offset != 0
                && offset.is_multiple_of(GENERATION_POLL_INTERVAL)
                && observer.should_interrupt_construction()
            {
                if let Some((_, _, _, Some(previous))) = best.take() {
                    observer.discard_trial(previous);
                }
                source_index.put(source, element);
                break 'elements;
            }
            if observer.owner_is_pinned(access.descriptor_index(), entity_index) {
                continue;
            }
            let length = access.list_len(observer.solution(), entity_index);
            for insertion_index in 0..=length {
                if observer.should_interrupt_construction() {
                    if let Some((_, _, _, Some(previous))) = best.take() {
                        observer.discard_trial(previous);
                    }
                    source_index.put(source, element);
                    break 'elements;
                }
                let trial = CheapestInsertionTrial {
                    source: CandidateTraceSource::ListCheapestInsertionTrial,
                    candidate_index: insertion_index,
                    element_source_index: source,
                    entity_index,
                    insertion_index,
                };
                let (score, trace_trial, returned_element) =
                    observer.evaluate_insertion(access, element, trial);
                element = returned_element;
                let Some(score) = score else {
                    if let Some(trace_trial) = trace_trial {
                        observer.discard_trial(trace_trial);
                    }
                    continue;
                };
                if best
                    .as_ref()
                    .is_none_or(|(_, _, best_score, _)| score > *best_score)
                {
                    if let Some((_, _, _, Some(previous))) = best.take() {
                        observer.discard_trial(previous);
                    }
                    best = Some((entity_index, insertion_index, score, trace_trial));
                } else if let Some(trace_trial) = trace_trial {
                    observer.discard_trial(trace_trial);
                }
            }
        }
        if observer.cancel_before_commit() {
            if let Some((_, _, _, Some(previous))) = best {
                observer.discard_trial(previous);
            }
            source_index.put(source, element);
            break;
        }
        if let Some((entity_index, insertion_index, score, trace_trial)) = best {
            if let Some(trace_trial) = trace_trial {
                observer.select_trial(trace_trial);
            }
            observer.commit_insertion(
                access,
                element,
                entity_index,
                insertion_index,
                score,
                trace_trial,
            );
            pending.committed();
        } else {
            source_index.put(source, element);
            pending.defer(source);
        }
    }
    observer.finish_construction();
}

fn legal_entities<S, A>(
    access: &A,
    solution: &S,
    element: &A::Element,
    entity_count: usize,
) -> CandidateEntityIter
where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
{
    access
        .owner_restriction(solution, entity_count, element)
        .candidates(entity_count)
}

// Sort only ordinals, then reuse their storage for the pending source IDs.
fn rank_downstream(
    elements: &[usize],
    durations: &[usize],
    mut stopped: impl FnMut() -> bool,
) -> Option<Vec<usize>> {
    let mut order = Vec::with_capacity(elements.len());
    for ordinal in 0..elements.len() {
        if ordinal.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        order.push(ordinal);
    }
    let key = |ordinal: usize| (Reverse(durations[ordinal]), ordinal);
    sort_observed(&mut order, |&a, &b| key(a).cmp(&key(b)), &mut stopped)?;
    for (index, ordinal) in order.iter_mut().enumerate() {
        if index.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        *ordinal = elements[*ordinal];
    }
    (!stopped()).then_some(order)
}

#[cfg(test)]
mod tests;
