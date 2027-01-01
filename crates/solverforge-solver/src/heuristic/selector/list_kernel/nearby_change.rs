//! Streamed distance-pruned relocation cursor.

use solverforge_core::domain::PlanningSolution;

use crate::heuristic::selector::list_support::ordered_index;
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor, MoveStreamContext,
};
use crate::heuristic::selector::nearby_list_support::BoundedNearbyCandidates;
use crate::heuristic::selector::precedence_route::PrecedenceRouteGraph;
use crate::list_placement::OwnerRestriction;
use crate::stats::choice::Observe;

use super::{ChangeEmitter, NearbyChangeProbe};

pub(crate) const STATIC_NEARBY_CHANGE_ENTITY_SALT: u64 = 0xA1EA_2B17_C4A4_0001;
pub(crate) const STATIC_NEARBY_CHANGE_SOURCE_SALT: u64 = 0xA1EA_2B17_C4A4_0002;

/// Canonical distance-pruned relocation cursor.
pub(crate) struct NearbyChangeCursor<S, E, P>
where
    S: PlanningSolution,
    E: ChangeEmitter<S>,
    P: NearbyChangeProbe<S>,
{
    pub(crate) store: CandidateStore<S, E::Move>,
    emitter: E,
    probe: P,
    entities: Vec<usize>,
    route_lens: Vec<usize>,
    entity_count: usize,
    context: MoveStreamContext,
    focus: usize,
    source_idx: usize,
    source_pos_offset: usize,
    current_source: (usize, usize),
    destinations: BoundedNearbyCandidates,
    destination_offset: usize,
    // A partial ranking is not ready for emission until this scan finishes.
    pending_destination: Option<usize>,
    fixed_to_current_entity: bool,
    precedence_route_graph: Option<PrecedenceRouteGraph>,
    descriptor_index: usize,
    source_salt: u64,
}

impl<S, E, P> NearbyChangeCursor<S, E, P>
where
    S: PlanningSolution,
    E: ChangeEmitter<S>,
    P: NearbyChangeProbe<S>,
{
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        emitter: E,
        probe: P,
        entities: Vec<usize>,
        route_lens: Vec<usize>,
        entity_count: usize,
        context: MoveStreamContext,
        fixed_to_current_entity: bool,
        max_nearby: usize,
        descriptor_index: usize,
        source_salt: u64,
    ) -> Self {
        Self {
            store: CandidateStore::new(),
            emitter,
            probe,
            focus: context.focused_source(descriptor_index, &entities),
            entities,
            route_lens,
            entity_count,
            context,
            source_idx: 0,
            source_pos_offset: 0,
            current_source: (0, 0),
            destinations: BoundedNearbyCandidates::new(max_nearby),
            destination_offset: 0,
            pending_destination: None,
            fixed_to_current_entity,
            precedence_route_graph: None,
            descriptor_index,
            source_salt,
        }
    }

    pub(crate) fn with_precedence_route_graph(
        mut self,
        precedence_route_graph: Option<PrecedenceRouteGraph>,
    ) -> Self {
        self.precedence_route_graph = precedence_route_graph;
        self
    }

    fn restriction_at(
        &self,
        solution: &S,
        entity: usize,
        position: usize,
    ) -> Option<OwnerRestriction> {
        self.probe
            .owner_restriction(solution, self.entity_count, entity, position)
    }

    fn load_next_source(&mut self, solution: &S, work: &mut impl Observe) -> bool {
        while self.source_idx < self.entities.len() {
            // Keep the original indices for pair uniqueness and distance ties.
            let source = if self.source_idx == 0 {
                self.focus
            } else if self.source_idx == self.focus {
                0
            } else {
                self.source_idx
            };
            let source_entity = self.entities[source];
            let source_len = self.route_lens[source];
            if source_len == 0 {
                self.source_idx += 1;
                self.source_pos_offset = 0;
                continue;
            }

            while self.source_pos_offset < source_len {
                if work.stopped() {
                    return false;
                }
                let source_position = ordered_index(
                    self.source_pos_offset,
                    source_len,
                    self.context,
                    self.source_salt ^ source_entity as u64 ^ self.descriptor_index as u64,
                );

                let source_restriction = self
                    .probe
                    .has_owner_binding()
                    .then(|| self.restriction_at(solution, source_entity, source_position))
                    .flatten();
                if self.probe.has_owner_binding() && source_restriction.is_none() {
                    if self.pending_destination.take().is_some() {
                        self.destinations.clear();
                    }
                    self.source_pos_offset += 1;
                    continue;
                }

                if self.pending_destination.is_none() {
                    self.destinations.clear();
                }
                let source_allowed =
                    source_restriction.is_none_or(|restriction| restriction.allows(source_entity));
                if source_allowed {
                    // Exclusive bound: `0..=len` compiles to an extra exhausted check per step.
                    for destination_position in
                        self.pending_destination.unwrap_or(0)..source_len + 1
                    {
                        if destination_position == source_position
                            || destination_position == source_position + 1
                        {
                            continue;
                        }
                        if let Some(graph) = &mut self.precedence_route_graph {
                            match graph.observed_change(
                                source_entity,
                                source_position,
                                destination_position,
                                work,
                            ) {
                                Some(cyclic) if !work.stopped() => {
                                    if cyclic {
                                        continue;
                                    }
                                }
                                _ => {
                                    self.pending_destination = Some(destination_position);
                                    return false;
                                }
                            }
                        }
                        let distance = self.probe.distance(
                            solution,
                            source_entity,
                            source_position,
                            source_entity,
                            destination_position.min(source_len.saturating_sub(1)),
                        );
                        if distance.is_finite() {
                            self.destinations.offer((
                                source_entity,
                                destination_position,
                                distance,
                            ));
                        }
                    }
                }

                self.pending_destination = None;
                self.source_pos_offset += 1;
                if !self.fixed_to_current_entity {
                    for (destination_idx, &destination_entity) in self.entities.iter().enumerate() {
                        if destination_idx == source {
                            continue;
                        }
                        // The owner restriction depends only on the destination entity.
                        if source_restriction
                            .is_some_and(|restriction| !restriction.allows(destination_entity))
                        {
                            continue;
                        }
                        let destination_len = self.route_lens[destination_idx];
                        for destination_position in 0..destination_len + 1 {
                            let reference_position =
                                destination_position.min(destination_len.saturating_sub(1));
                            let distance = self.probe.distance(
                                solution,
                                source_entity,
                                source_position,
                                destination_entity,
                                reference_position,
                            );
                            if distance.is_finite() {
                                self.destinations.offer((
                                    destination_entity,
                                    destination_position,
                                    distance,
                                ));
                            }
                        }
                    }
                }

                if self.destinations.is_empty() {
                    continue;
                }
                self.current_source = (source_entity, source_position);
                self.destination_offset = 0;
                return true;
            }

            self.source_idx += 1;
            self.source_pos_offset = 0;
        }
        false
    }

    #[inline(always)]
    pub(crate) fn pull(&mut self, solution: &S, work: &mut impl Observe) -> Option<E::Move> {
        if work.stopped() {
            return None;
        }
        if (self.pending_destination.is_some()
            || self.destination_offset >= self.destinations.len())
            && !self.load_next_source(solution, work)
        {
            return None;
        }
        let (source_entity, source_position) = self.current_source;
        let (destination_entity, destination_position) = self.destinations.destination(
            self.context
                .nearby_rank(self.destination_offset, self.destinations.len()),
        );
        self.destination_offset += 1;
        Some(self.emitter.emit_change(
            source_entity,
            source_position,
            destination_entity,
            destination_position,
        ))
    }
}

impl<S, E, P> MoveCursor<S, E::Move> for NearbyChangeCursor<S, E, P>
where
    S: PlanningSolution,
    E: ChangeEmitter<S>,
    P: NearbyChangeProbe<S>,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        self.pull(solution, &mut ()).map(|mov| self.store.push(mov))
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, E::Move>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> E::Move {
        self.store.take_candidate(id)
    }

    #[inline(always)]
    fn next_owned_candidate(&mut self, solution: &S) -> Option<E::Move> {
        self.pull(solution, &mut ())
    }

    #[inline(always)]
    fn next_owned_candidate_matching(
        &mut self,
        solution: &S,
        predicate: for<'a> fn(MoveCandidateRef<'a, S, E::Move>) -> bool,
    ) -> Option<E::Move> {
        loop {
            let mov = self.pull(solution, &mut ())?;
            if predicate(MoveCandidateRef::Borrowed(&mov)) {
                return Some(mov);
            }
        }
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}
#[cfg(test)]
mod tests;
