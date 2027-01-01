//! Canonical streamed contiguous-sublist exchange cursor.

use solverforge_core::domain::PlanningSolution;

use crate::heuristic::selector::list_support::ordered_index;
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor, MoveStreamContext,
};
use crate::heuristic::selector::precedence_route::PrecedenceRouteGraph;
use crate::stats::choice::Observe;

use super::{SelectedListOwners, SublistSwapEmitter};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListSegment {
    start: usize,
    end: usize,
}

#[derive(Clone)]
struct SublistSegmentCursor {
    entity: usize,
    route_len: usize,
    min_segment_size: usize,
    max_segment_size: usize,
    descriptor_index: usize,
    start_offset: usize,
    size_offset: usize,
    current_start: Option<usize>,
    current_size_count: usize,
}

impl SublistSegmentCursor {
    fn new(
        entity: usize,
        route_len: usize,
        min_segment_size: usize,
        max_segment_size: usize,
        descriptor_index: usize,
    ) -> Self {
        Self {
            entity,
            route_len,
            min_segment_size,
            max_segment_size,
            descriptor_index,
            start_offset: 0,
            size_offset: 0,
            current_start: None,
            current_size_count: 0,
        }
    }

    fn peek(
        &mut self,
        context: MoveStreamContext,
        work: &mut impl Observe,
    ) -> Result<Option<ListSegment>, ()> {
        loop {
            if work.stopped() {
                return Err(());
            }
            if self.route_len < self.min_segment_size {
                return Ok(None);
            }
            if let Some(start) = self.current_start {
                if self.size_offset < self.current_size_count {
                    let segment_size = self.min_segment_size
                        + ordered_index(
                            self.size_offset,
                            self.current_size_count,
                            context,
                            0x5B15_75A0_9000_0003 ^ self.entity as u64 ^ start as u64,
                        );
                    return Ok(Some(ListSegment {
                        start,
                        end: start + segment_size,
                    }));
                }
                self.current_start = None;
            }

            if self.start_offset >= self.route_len {
                return Ok(None);
            }
            let start = ordered_index(
                self.start_offset,
                self.route_len,
                context,
                0x5B15_75A0_9000_0002 ^ self.entity as u64 ^ self.descriptor_index as u64,
            );
            self.start_offset += 1;
            let max_valid = self.max_segment_size.min(self.route_len - start);
            if max_valid < self.min_segment_size {
                continue;
            }
            self.current_start = Some(start);
            self.current_size_count = max_valid - self.min_segment_size + 1;
            self.size_offset = 0;
        }
    }
}

pub(crate) const STATIC_SUBLIST_SWAP_ENTITY_SALT: u64 = 0x5B15_75A0_9000_0001;

/// Streams contiguous-sublist exchange coordinates exactly once.
pub(crate) struct SublistSwapCursor<S, E>
where
    S: PlanningSolution,
    E: SublistSwapEmitter<S>,
{
    pub(crate) store: CandidateStore<S, E::Move>,
    emitter: E,
    entities: Vec<usize>,
    route_lens: Vec<usize>,
    context: MoveStreamContext,
    owners: SelectedListOwners,
    precedence_route_graph: Option<PrecedenceRouteGraph>,
    first_entity_idx: usize,
    first_segments: Option<SublistSegmentCursor>,
    first_segment: Option<ListSegment>,
    second_entity_idx: usize,
    second_segments: Option<SublistSegmentCursor>,
    min_segment_size: usize,
    max_segment_size: usize,
    descriptor_index: usize,
}

impl<S, E> SublistSwapCursor<S, E>
where
    S: PlanningSolution,
    E: SublistSwapEmitter<S>,
{
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        emitter: E,
        entities: Vec<usize>,
        route_lens: Vec<usize>,
        context: MoveStreamContext,
        min_segment_size: usize,
        max_segment_size: usize,
        owners: SelectedListOwners,
        descriptor_index: usize,
    ) -> Self {
        Self {
            store: CandidateStore::new(),
            emitter,
            entities,
            route_lens,
            context,
            owners,
            precedence_route_graph: None,
            first_entity_idx: 0,
            first_segments: None,
            first_segment: None,
            second_entity_idx: 0,
            second_segments: None,
            min_segment_size,
            max_segment_size,
            descriptor_index,
        }
    }

    pub(crate) fn with_precedence_route_graph(
        mut self,
        precedence_route_graph: Option<PrecedenceRouteGraph>,
    ) -> Self {
        self.precedence_route_graph = precedence_route_graph;
        self
    }

    fn segment_cursor(&self, entity_idx: usize) -> SublistSegmentCursor {
        SublistSegmentCursor::new(
            self.entities[entity_idx],
            self.route_lens[entity_idx],
            self.min_segment_size,
            self.max_segment_size,
            self.descriptor_index,
        )
    }

    fn next_first_segment(&mut self, work: &mut impl Observe) -> Option<ListSegment> {
        loop {
            if self.first_entity_idx >= self.entities.len() {
                return None;
            }
            if self.first_segments.is_none() {
                self.first_segments = Some(self.segment_cursor(self.first_entity_idx));
            }
            let cursor = self
                .first_segments
                .as_mut()
                .expect("first cursor initialized");
            if let Some(first) = cursor.peek(self.context, work).ok()? {
                cursor.size_offset += 1;
                self.first_segment = Some(first);
                self.second_entity_idx = self.first_entity_idx;
                self.second_segments = None;
                return Some(first);
            }
            self.first_entity_idx += 1;
            self.first_segments = None;
            self.first_segment = None;
            self.second_entity_idx = self.first_entity_idx;
            self.second_segments = None;
        }
    }

    #[inline(always)]
    pub(crate) fn pull(&mut self, work: &mut impl Observe) -> Option<E::Move> {
        loop {
            if self.first_entity_idx >= self.entities.len() {
                return None;
            }
            let first = match self.first_segment {
                Some(first) => first,
                None => self.next_first_segment(work)?,
            };
            let first_entity = self.entities[self.first_entity_idx];
            if self.second_entity_idx < self.first_entity_idx {
                self.second_entity_idx = self.first_entity_idx;
                self.second_segments = None;
            }

            while self.second_entity_idx < self.entities.len() {
                if self.owners.is_fixed_to_current()
                    && self.second_entity_idx != self.first_entity_idx
                {
                    break;
                }
                let second_entity = self.entities[self.second_entity_idx];
                if self.second_segments.is_none() {
                    self.second_segments = Some(self.segment_cursor(self.second_entity_idx));
                }
                let cursor = self
                    .second_segments
                    .as_mut()
                    .expect("second cursor initialized");
                while let Some(second) = cursor.peek(self.context, work).ok()? {
                    let allowed = (self.first_entity_idx != self.second_entity_idx
                        || (second.start >= first.end && first != second))
                        && (!self.owners.is_present()
                            || (self.owners.segment_allows(
                                self.first_entity_idx,
                                first.start,
                                first.end,
                                second_entity,
                            ) && self.owners.segment_allows(
                                self.second_entity_idx,
                                second.start,
                                second.end,
                                first_entity,
                            )));
                    let cycle = match &mut self.precedence_route_graph {
                        Some(graph) if allowed && first_entity == second_entity => {
                            let cyclic = graph.observed_sublist_swap(
                                first_entity,
                                first.start,
                                first.end,
                                second.start,
                                second.end,
                                work,
                            )?;
                            if work.stopped() {
                                return None;
                            }
                            cyclic
                        }
                        _ => false,
                    };
                    cursor.size_offset += 1;
                    if !allowed || cycle {
                        continue;
                    }
                    return Some(self.emitter.emit_sublist_swap(
                        first_entity,
                        first.start,
                        first.end,
                        second_entity,
                        second.start,
                        second.end,
                    ));
                }
                self.second_entity_idx += 1;
                self.second_segments = None;
            }
            self.first_segment = None;
            self.second_entity_idx = self.first_entity_idx;
            self.second_segments = None;
        }
    }
}

impl<S, E> MoveCursor<S, E::Move> for SublistSwapCursor<S, E>
where
    S: PlanningSolution,
    E: SublistSwapEmitter<S>,
{
    fn next_candidate(&mut self, _solution: &S) -> Option<CandidateId> {
        self.pull(&mut ()).map(|mov| self.store.push(mov))
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, E::Move>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> E::Move {
        self.store.take_candidate(id)
    }

    #[inline(never)]
    fn next_owned_candidate(&mut self, _solution: &S) -> Option<E::Move> {
        self.pull(&mut ())
    }

    fn next_owned_candidate_matching(
        &mut self,
        _solution: &S,
        predicate: for<'a> fn(MoveCandidateRef<'a, S, E::Move>) -> bool,
    ) -> Option<E::Move> {
        loop {
            let mov = self.pull(&mut ())?;
            if predicate(MoveCandidateRef::Borrowed(&mov)) {
                return Some(mov);
            }
        }
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}
