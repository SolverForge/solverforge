//! Resource-aware cursors for the compiled local-search carrier.

#[cfg(test)]
mod scalar_neighborhood;

use std::fmt::Debug;

use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use solverforge_config::SelectionOrder;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::selector::GroupedScalarCursor;
use crate::builder::RuntimeCandidateMetricBinding;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::decorator::ResourceVecUnionMoveCursor;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidatePosition, CandidateStore, MoveCandidateRef, MoveCursor,
    ResourceMoveCursor,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::scalar_neighborhood::RuntimeScalarNeighborhoodCursor;

use super::super::RuntimeListNeighborhoodCursor;
use super::leaf::{ProviderPhase, RuntimeProviderNeighborhoodCursor};
use super::r#move::RuntimeNeighborhoodMove;

#[allow(clippy::large_enum_variant)]
enum RuntimeNeighborhoodLeafCursorInner<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    Scalar(RuntimeScalarNeighborhoodCursor<'a, S>),
    List(RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM>),
    /// `None` on the step-close return path after the grouped cursor was
    /// extracted with its pooled assignment base.
    Grouped(Option<GroupedScalarCursor<'a, S>>),
    Provider(RuntimeProviderNeighborhoodCursor<'a, S>),
}

/// Maps one concrete frozen leaf into the one runtime carrier while retaining
/// candidate ownership in a cursor-local store. It is not a second selector:
/// the flat union owns scheduling and lends provider resources exactly here.
pub(crate) struct RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    inner: RuntimeNeighborhoodLeafCursorInner<'a, S, V, DM, IDM>,
    store: CandidateStore<S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>>,
}

impl<'a, S, V, DM, IDM> RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn scalar(cursor: RuntimeScalarNeighborhoodCursor<'a, S>) -> Self {
        Self {
            inner: RuntimeNeighborhoodLeafCursorInner::Scalar(cursor),
            store: CandidateStore::new(),
        }
    }

    pub(super) fn list(cursor: RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM>) -> Self {
        Self {
            inner: RuntimeNeighborhoodLeafCursorInner::List(cursor),
            store: CandidateStore::new(),
        }
    }

    pub(super) fn grouped(cursor: GroupedScalarCursor<'a, S>) -> Self {
        Self {
            inner: RuntimeNeighborhoodLeafCursorInner::Grouped(Some(cursor)),
            store: CandidateStore::new(),
        }
    }

    pub(super) fn provider(cursor: RuntimeProviderNeighborhoodCursor<'a, S>) -> Self {
        Self {
            inner: RuntimeNeighborhoodLeafCursorInner::Provider(cursor),
            store: CandidateStore::new(),
        }
    }

    /// Reuses a pooled candidate-ID table from the leaf's retained state.
    pub(super) fn with_position_pool(mut self, pool: Vec<CandidatePosition>) -> Self {
        self.store = CandidateStore::with_position_pool(pool);
        self
    }

    /// Stores the leaf's next move. Each arm wraps its concrete move at the
    /// push, so a small scalar move is not first returned as a full-size
    /// carrier value and copied again into the store.
    fn push_next(
        &mut self,
        director: &impl Director<S>,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        let solution = director.working_solution();
        let store = &mut self.store;
        match &mut self.inner {
            RuntimeNeighborhoodLeafCursorInner::Scalar(cursor) => {
                let (draw, mov) = cursor.pull_draw(solution, work, &mut resources.pillars)?;
                if let Some(mov) = mov {
                    let stored = store.push(RuntimeNeighborhoodMove::Scalar(mov));
                    let Some(id) = draw else { return Some(stored) };
                    cursor.bind_draw(id, stored);
                }
                draw
            }
            RuntimeNeighborhoodLeafCursorInner::List(cursor) => {
                let mov = cursor.pull_with_timing(
                    solution,
                    work,
                    |descriptor| director.precedence_timing(descriptor),
                    &mut resources.groups,
                )?;
                Some(store.push(RuntimeNeighborhoodMove::List(mov)))
            }
            RuntimeNeighborhoodLeafCursorInner::Grouped(cursor) => {
                let cursor = cursor
                    .as_mut()
                    .expect("grouped leaf cursor must remain live during the step");
                let id = cursor.pull_group(
                    solution,
                    &mut || false,
                    work,
                    |descriptor, subset, rows| director.penalized_rows(descriptor, subset, rows),
                    |descriptor, members| director.penalized_sequences(descriptor, members),
                )?;
                let mov = cursor.take_candidate(id);
                Some(store.push(RuntimeNeighborhoodMove::Grouped(mov)))
            }
            RuntimeNeighborhoodLeafCursorInner::Provider(cursor) => {
                if work.ledger().is_some_and(|w| w.defer_effect()) {
                    return None;
                }
                let candidate = cursor.next_candidate(solution, resources, work)?;
                let (source, mov) = cursor.cursor_mut().transfer(candidate);
                if let Some(mov) = mov {
                    let stored = store.push(RuntimeNeighborhoodMove::Provider(mov));
                    debug_assert_eq!(stored, source);
                }
                Some(candidate)
            }
        }
    }

    fn release_draw(&mut self, index: CandidateId) -> Option<(CandidateId, bool)> {
        match &mut self.inner {
            RuntimeNeighborhoodLeafCursorInner::Scalar(cursor) => cursor.release_draw(index),
            RuntimeNeighborhoodLeafCursorInner::Provider(cursor) => {
                cursor.cursor_mut().release_draw(index)
            }
            _ => Some((index, true)),
        }
    }

    fn retaining(&mut self) -> Option<&mut Option<usize>> {
        match &mut self.inner {
            RuntimeNeighborhoodLeafCursorInner::Scalar(cursor) => Some(&mut cursor.retaining),
            RuntimeNeighborhoodLeafCursorInner::Provider(cursor) => Some(&mut cursor.retaining),
            _ => None,
        }
    }
}

impl<'a, S, V, DM, IDM>
    ResourceMoveCursor<
        S,
        RuntimeNeighborhoodMove<'a, S, V, DM, IDM>,
        ProviderPhase<'a, S, V, DM, IDM>,
    > for RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    type View<'v>
        = MoveCandidateRef<'v, S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>>
    where
        Self: 'v,
        RuntimeNeighborhoodMove<'a, S, V, DM, IDM>: 'v;

    fn next_candidate_with_resources<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
    ) -> Option<CandidateId> {
        self.push_next(director, resources, &mut ())
    }

    fn pull_observed<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        self.push_next(director, resources, work)
    }

    fn candidate(
        &self,
        index: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>>> {
        let index = match &self.inner {
            RuntimeNeighborhoodLeafCursorInner::Scalar(cursor) => cursor.draw_source(index)?,
            RuntimeNeighborhoodLeafCursorInner::Provider(cursor) => cursor.source(index)?,
            _ => index,
        };
        self.store.candidate(index)
    }

    fn take_candidate(&mut self, index: CandidateId) -> RuntimeNeighborhoodMove<'a, S, V, DM, IDM> {
        let (source, last) = self.release_draw(index).expect("live draw");
        if last {
            if let Some(retaining) = self.retaining() {
                *retaining = None;
            }
        } else if let Some(slot) = self.retaining().and_then(|slot| *slot) {
            // Cartesian retention moves the unique source into the step arena.
            // Leave just its coordinate in this opening until the last draw.
            let stored = self.store.get_mut(source).unwrap();
            if let RuntimeNeighborhoodMove::Draw(i) = stored {
                return RuntimeNeighborhoodMove::Draw(*i);
            }
            return std::mem::replace(stored, RuntimeNeighborhoodMove::Draw(slot));
        } else {
            match &mut self.inner {
                RuntimeNeighborhoodLeafCursorInner::Scalar(cursor) => cursor.select_source(source),
                RuntimeNeighborhoodLeafCursorInner::Provider(cursor) => {
                    cursor.cursor_mut().select_source(source)
                }
                _ => unreachable!("only draw schedules can share a source"),
            }
        }
        self.store.take_candidate(source)
    }

    fn apply_owned_candidate<D: Director<S>>(
        &mut self,
        index: CandidateId,
        score_director: &mut D,
    ) {
        use crate::builder::selector::types::SequentialMoveCarrier;
        self.take_candidate(index).apply_owned(score_director);
    }

    fn release_candidate(&mut self, index: CandidateId) -> bool {
        self.release_draw(index)
            .is_some_and(|(source, last)| !last || self.store.release_candidate(source))
    }

    fn selector_index(&self, _index: CandidateId) -> Option<usize> {
        None
    }
}

/// The one canonical resource-aware union over a compiled flat leaf set.
pub(crate) struct RuntimeNeighborhoodFlatCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    inner: ResourceVecUnionMoveCursor<
        S,
        RuntimeNeighborhoodMove<'a, S, V, DM, IDM>,
        RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM>,
    >,
    candidate_order: SelectionOrder,
    candidate_metric: Option<&'a RuntimeCandidateMetricBinding<S>>,
    candidate_seed: u64,
    ordered_candidates: Option<Vec<CandidateId>>,
    ordered_offset: usize,
}

impl<'a, S, V, DM, IDM> RuntimeNeighborhoodFlatCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn new(
        inner: ResourceVecUnionMoveCursor<
            S,
            RuntimeNeighborhoodMove<'a, S, V, DM, IDM>,
            RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM>,
        >,
        candidate_order: SelectionOrder,
        candidate_metric: Option<&'a RuntimeCandidateMetricBinding<S>>,
        context: MoveStreamContext,
    ) -> Self {
        Self {
            inner,
            candidate_order,
            candidate_metric,
            candidate_seed: context.random_seed(0xA17E_93C4_D58B_6201),
            ordered_candidates: None,
            ordered_offset: 0,
        }
    }

    /// Pooled state moves back into the retained flat state on the
    /// step-close path: grouped assignment bases into their leaf slots, and
    /// the candidate-ID tables, so the next step reuses their capacity.
    pub(super) fn reclaim_pooled<const ROW_CLOSE: bool>(
        &mut self,
        stream_state: &mut super::leaf::RuntimeNeighborhoodFlatStreamState,
    ) {
        if !ROW_CLOSE {
            stream_state.discovered = self.inner.take_discovered_pool();
        }
        for ((leaf_cursor, slot), positions) in self
            .inner
            .child_cursors_mut()
            .iter_mut()
            .zip(stream_state.leaves.iter_mut())
            .zip(stream_state.positions.iter_mut())
        {
            if !ROW_CLOSE {
                *positions = leaf_cursor.store.take_position_pool();
            }
            match (&mut leaf_cursor.inner, slot) {
                (
                    RuntimeNeighborhoodLeafCursorInner::Scalar(cursor),
                    super::leaf::RuntimeNeighborhoodLeafStreamState::Scalar(Some(state)),
                ) => cursor.reclaim_stream(state),
                _ if ROW_CLOSE => {}
                (
                    RuntimeNeighborhoodLeafCursorInner::Grouped(grouped),
                    super::leaf::RuntimeNeighborhoodLeafStreamState::Grouped(pooled),
                ) => {
                    if let Some(grouped) = grouped.take() {
                        *pooled = grouped.into_pooled_assignment();
                    }
                }

                _ => {}
            }
        }
    }

    pub(super) fn retain(
        &mut self,
        id: CandidateId,
        slot: usize,
    ) -> (RuntimeNeighborhoodMove<'a, S, V, DM, IDM>, bool) {
        let index = self.inner.selector_index(id).unwrap();
        if let Some(retaining) = self.inner.child_cursors_mut()[index].retaining() {
            *retaining = Some(slot);
        }
        let mov = self.inner.take_candidate(id);
        let pinned = self.inner.child_cursors_mut()[index]
            .retaining()
            .and_then(Option::take)
            .is_some();
        (mov, pinned)
    }
}

impl<'a, S, V, DM, IDM>
    ResourceMoveCursor<
        S,
        RuntimeNeighborhoodMove<'a, S, V, DM, IDM>,
        ProviderPhase<'a, S, V, DM, IDM>,
    > for RuntimeNeighborhoodFlatCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    type View<'v>
        = MoveCandidateRef<'v, S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>>
    where
        Self: 'v,
        RuntimeNeighborhoodMove<'a, S, V, DM, IDM>: 'v;

    fn next_candidate_with_resources<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
    ) -> Option<CandidateId> {
        self.pull_observed(director, resources, &mut ())
    }

    fn pull_observed<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        let mut discovery = order::Discovery {
            work,
            ranking: self.candidate_order.requires_complete_stream(),
        };
        if discovery.ranking {
            if self.ordered_candidates.is_none()
                && discovery.work.ledger().is_some_and(|w| w.defer_effect())
            {
                return None;
            }
            self.prepare_order(director, resources, &mut discovery)?;
            let candidate = self
                .ordered_candidates
                .as_ref()
                .and_then(|candidates| candidates.get(self.ordered_offset))
                .copied();
            if let (Some(w), Some(id)) = (work.ledger(), candidate) {
                w.attempt(w.node, self.inner.selector_index(id).unwrap(), true, false);
            }
            self.ordered_offset += usize::from(candidate.is_some());
            candidate
        } else {
            if let Some(w) = discovery.work.ledger() {
                w.learn_family = w.protect_effects
                    && matches!(
                        self.candidate_order,
                        SelectionOrder::Random | SelectionOrder::Shuffled
                    );
            }
            self.inner
                .pull_observed(director, resources, &mut discovery)
        }
    }

    fn candidate(
        &self,
        index: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>>> {
        self.inner.candidate(index)
    }

    fn take_candidate(&mut self, index: CandidateId) -> RuntimeNeighborhoodMove<'a, S, V, DM, IDM> {
        self.inner.take_candidate(index)
    }

    fn apply_owned_candidate<D: Director<S>>(
        &mut self,
        index: CandidateId,
        score_director: &mut D,
    ) {
        self.inner.apply_owned_candidate(index, score_director);
    }

    fn release_candidate(&mut self, index: CandidateId) -> bool {
        self.inner.release_candidate(index)
    }

    fn selector_index(&self, index: CandidateId) -> Option<usize> {
        self.inner.selector_index(index)
    }
}
mod order;
