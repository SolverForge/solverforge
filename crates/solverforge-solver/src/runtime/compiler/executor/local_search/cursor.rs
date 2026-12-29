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
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor, ResourceMoveCursor,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::scalar_neighborhood::RuntimeScalarNeighborhoodCursor;

use super::super::RuntimeListNeighborhoodCursor;
use super::leaf::{ProviderExecutionResources, RuntimeProviderNeighborhoodCursor};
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
    pub(super) fn with_position_pool(mut self, pool: Vec<Option<usize>>) -> Self {
        self.store = CandidateStore::with_position_pool(pool);
        self
    }

    /// Stores the leaf's next move. Each arm wraps its concrete move at the
    /// push, so a small scalar move is not first returned as a full-size
    /// carrier value and copied again into the store.
    fn push_next(
        &mut self,
        director: &impl Director<S>,
        resources: &mut ProviderExecutionResources<S>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        let solution = director.working_solution();
        let store = &mut self.store;
        match &mut self.inner {
            RuntimeNeighborhoodLeafCursorInner::Scalar(cursor) => {
                let mov = cursor.pull_move(solution, work)?;
                Some(store.push(RuntimeNeighborhoodMove::Scalar(mov)))
            }
            RuntimeNeighborhoodLeafCursorInner::List(cursor) => {
                let mov = cursor.pull_with_timing(solution, work, |descriptor| {
                    director.precedence_timing(descriptor)
                })?;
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
                let mov = cursor.cursor_mut().take_candidate(candidate);
                Some(store.push(RuntimeNeighborhoodMove::Provider(mov)))
            }
        }
    }
}

impl<'a, S, V, DM, IDM>
    ResourceMoveCursor<S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>, ProviderExecutionResources<S>>
    for RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn next_candidate_with_resources<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderExecutionResources<S>,
    ) -> Option<CandidateId> {
        self.push_next(director, resources, &mut ())
    }

    fn pull_observed<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderExecutionResources<S>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        self.push_next(director, resources, work)
    }

    fn candidate(
        &self,
        index: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>>> {
        self.store.candidate(index)
    }

    fn take_candidate(&mut self, index: CandidateId) -> RuntimeNeighborhoodMove<'a, S, V, DM, IDM> {
        self.store.take_candidate(index)
    }

    fn apply_owned_candidate<D: Director<S>>(
        &mut self,
        index: CandidateId,
        score_director: &mut D,
    ) {
        self.take_candidate(index).do_move(score_director);
    }

    fn release_candidate(&mut self, index: CandidateId) -> bool {
        self.store.release_candidate(index)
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
    candidate_metric: Option<RuntimeCandidateMetricBinding<S>>,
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
        candidate_metric: Option<RuntimeCandidateMetricBinding<S>>,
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
                    super::leaf::RuntimeNeighborhoodLeafStreamState::Scalar(state),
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
                (
                    RuntimeNeighborhoodLeafCursorInner::List(cursor),
                    super::leaf::RuntimeNeighborhoodLeafStreamState::List(state),
                ) => state.reclaim(cursor),
                _ => {}
            }
        }
    }

    fn prepare_order<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderExecutionResources<S>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<()> {
        if self.ordered_candidates.is_some() {
            return Some(());
        }
        let metric = self
            .candidate_metric
            .as_ref()
            .expect("sorted and probabilistic selectors must retain their compiled metric");
        let mut candidates = Vec::new();
        // The metric can signal cancellation itself. Do not start another
        // pull or publish a partially ranked stream after that callback.
        loop {
            if work.stopped() {
                return None;
            }
            let Some(candidate_id) = self.inner.pull_observed(
                director,
                resources,
                &mut crate::stats::choice::ControlOnly(work),
            ) else {
                break;
            };
            if work.stopped() {
                return None;
            }
            let candidate = self
                .inner
                .candidate(candidate_id)
                .expect("discovered metric candidate must remain valid");
            let identity = candidate
                .candidate_trace_identity()
                .expect("compiled runtime candidate must expose a logical identity");
            // The enclosing choice pays for the complete scan on first use,
            // including candidates that receive zero probability.
            if let Some(cost) = work.meter() {
                cost.probes += 1;
            }
            let value = metric.measure(director.working_solution(), &identity);
            assert!(
                value.is_finite(),
                "candidate metric `{}` returned a non-finite value",
                metric.name()
            );
            candidates.push((candidate_id, value));
        }

        match self.candidate_order {
            SelectionOrder::Sorted => {}
            SelectionOrder::Probabilistic => {
                let mut rng = StdRng::seed_from_u64(self.candidate_seed);
                let mut weighted = Vec::with_capacity(candidates.len());
                for (candidate_id, weight) in candidates {
                    if work.stopped() {
                        return None;
                    }
                    assert!(
                        weight >= 0.0,
                        "candidate metric `{}` returned a negative probabilistic weight",
                        metric.name()
                    );
                    if weight == 0.0 {
                        assert!(self.inner.release_candidate(candidate_id));
                        continue;
                    }
                    let draw = rng.random::<f64>().max(f64::MIN_POSITIVE);
                    weighted.push((candidate_id, -draw.ln() / weight));
                }
                candidates = weighted;
            }
            SelectionOrder::Original | SelectionOrder::Random | SelectionOrder::Shuffled => {
                unreachable!("only metric-backed candidate orders materialize a stream")
            }
        }
        candidates.sort_by(|(_, left), (_, right)| {
            if let Some(cost) = work.meter() {
                cost.comparisons += 1;
            }
            left.total_cmp(right)
        });
        if work.stopped() {
            return None;
        }
        self.ordered_candidates = Some(
            candidates
                .into_iter()
                .map(|(candidate_id, _)| candidate_id)
                .collect(),
        );
        Some(())
    }
}

impl<'a, S, V, DM, IDM>
    ResourceMoveCursor<S, RuntimeNeighborhoodMove<'a, S, V, DM, IDM>, ProviderExecutionResources<S>>
    for RuntimeNeighborhoodFlatCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn next_candidate_with_resources<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderExecutionResources<S>,
    ) -> Option<CandidateId> {
        self.pull_observed(director, resources, &mut ())
    }

    fn pull_observed<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderExecutionResources<S>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        if self.candidate_order.requires_complete_stream() {
            if self.ordered_candidates.is_none() && work.ledger().is_some_and(|w| w.defer_effect())
            {
                return None;
            }
            self.prepare_order(director, resources, work)?;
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
            if let Some(w) = work.ledger() {
                w.learn_family = w.protect_effects
                    && matches!(
                        self.candidate_order,
                        SelectionOrder::Random | SelectionOrder::Shuffled
                    );
            }
            self.inner.pull_observed(director, resources, work)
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
