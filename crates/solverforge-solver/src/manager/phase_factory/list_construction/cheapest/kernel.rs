//! Canonical source-indexed cheapest-insertion enumeration.

use std::cmp::Reverse;

use solverforge_core::domain::PlanningSolution;

use super::super::ScoredListConstructionAccess;
use crate::builder::context::{RuntimeListSourceIndex, SourceElement};
use crate::list_placement::CandidateEntityIter;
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
    source_index: &RuntimeListSourceIndex<A::Element>,
    bound_unassigned: &[SourceElement<A::Element>],
    observer: &mut O,
) where
    S: PlanningSolution,
    S::Score: Copy + Ord,
    A: ScoredListConstructionAccess<S>,
    O: CheapestInsertionObserver<S, A>,
{
    let entity_count = access.entity_count(observer.solution());
    let mut elements =
        order_unassigned_elements(access, observer.solution(), bound_unassigned.to_vec());
    if elements.is_empty() || entity_count == 0 {
        observer.finish_without_work();
        return;
    }
    if let Some(downstream) = super::super::graph::ranked_durations(
        access,
        observer.solution(),
        source_index,
        &elements,
        || observer.setup_should_stop(),
    ) {
        let mut ranked = elements.into_iter().zip(downstream).collect::<Vec<_>>();
        ranked.sort_by_key(|(_, downstream)| Reverse(*downstream));
        elements = ranked.into_iter().map(|(entry, _)| entry).collect();
    }

    'elements: for entry in elements {
        if observer.should_interrupt_construction() {
            break;
        }
        let mut best = None;
        let mut element_cycle = Some(entry.element.clone());
        for entity_index in
            legal_entities(access, observer.solution(), &entry.element, entity_count)
        {
            if observer.owner_is_pinned(access.descriptor_index(), entity_index) {
                continue;
            }
            let length = access.list_len(observer.solution(), entity_index);
            for insertion_index in 0..=length {
                if observer.should_interrupt_construction() {
                    if let Some((_, _, _, Some(previous))) = best.take() {
                        observer.discard_trial(previous);
                    }
                    break 'elements;
                }
                let trial = CheapestInsertionTrial {
                    source: CandidateTraceSource::ListCheapestInsertionTrial,
                    candidate_index: insertion_index,
                    element_source_index: entry.source_index,
                    entity_index,
                    insertion_index,
                };
                let element = element_cycle
                    .take()
                    .expect("cheapest element cycle must persist while trials continue");
                let (score, trace_trial, returned_element) =
                    observer.evaluate_insertion(access, element, trial);
                element_cycle = Some(returned_element);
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
        if let Some((entity_index, insertion_index, score, trace_trial)) = best {
            if let Some(trace_trial) = trace_trial {
                observer.select_trial(trace_trial);
            }
            observer.commit_insertion(
                access,
                element_cycle
                    .take()
                    .expect("cheapest element cycle must persist for the committed element"),
                entity_index,
                insertion_index,
                score,
                trace_trial,
            );
        }
    }
    observer.finish_construction();
}

fn order_unassigned_elements<S, A>(
    access: &A,
    solution: &S,
    mut elements: Vec<SourceElement<A::Element>>,
) -> Vec<SourceElement<A::Element>>
where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
{
    elements.sort_by_key(|entry| {
        (
            access.construction_order_key(solution, &entry.element),
            entry.source_index,
        )
    });
    elements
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
