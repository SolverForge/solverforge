//! Canonical vector-backed union scheduling for selector composition.

use std::marker::PhantomData;

use solverforge_config::{UnionSelectionOrder, UnionWeighting};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveCandidateRef, MoveCursor, MoveStreamContext, ResourceMoveCursor,
};

/// Applies the canonical union child-context rule without retaining a frozen
/// `VecUnionSelector` declaration.
///
/// Stateful composition executions consume that declaration so they can own
/// one stream-state tree for the whole solve. They call this helper instead
/// of recreating union seeding or ordering behavior at the phase boundary.
pub(crate) fn union_child_context(
    _selection_order: UnionSelectionOrder,
    context: MoveStreamContext,
) -> MoveStreamContext {
    context
}

/// Half-open draw intervals in declaration order. Repeated ends disable a
/// lane. The unretired random schedule uses these boundaries directly.
#[derive(Clone, Debug, Default)]
pub(crate) struct FixedWeights {
    ends: Vec<u128>,
    enabled: usize,
}

impl FromIterator<u64> for FixedWeights {
    fn from_iter<I: IntoIterator<Item = u64>>(weights: I) -> Self {
        let mut total = 0;
        let mut enabled = 0;
        let ends = weights
            .into_iter()
            .map(|weight| {
                total += u128::from(weight);
                enabled += usize::from(weight != 0);
                total
            })
            .collect();
        Self { ends, enabled }
    }
}
impl FixedWeights {
    pub(crate) fn compile(weights: &[u64]) -> Self {
        weights.iter().copied().collect()
    }
    #[cfg(test)]
    pub(crate) fn intervals(&self) -> &[u128] {
        &self.ends
    }
    pub(crate) fn enabled(&self) -> usize {
        self.enabled
    }
    pub(crate) fn weight(&self, i: usize) -> u64 {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        (self.ends[i] - start) as u64
    }
}

pub(crate) enum UnionWeights<'a> {
    Equal(usize),
    Owned(Vec<u64>),
    Fixed(&'a FixedWeights),
    Promoted {
        fixed: &'a FixedWeights,
        lanes: &'a [bool],
        peak: u64,
    },
}
impl<'a> From<Vec<u64>> for UnionWeights<'a> {
    fn from(weights: Vec<u64>) -> Self {
        Self::Owned(weights)
    }
}
impl UnionWeights<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Equal(n) => *n,
            Self::Owned(v) => v.len(),
            Self::Fixed(f) | Self::Promoted { fixed: f, .. } => f.ends.len(),
        }
    }
    fn weight(&self, i: usize) -> u64 {
        match self {
            Self::Equal(_) => 1,
            Self::Owned(v) => v[i],
            Self::Fixed(f) => f.weight(i),
            Self::Promoted { fixed, lanes, peak } => {
                let w = fixed.weight(i);
                if w != 0 && lanes.get(i) == Some(&true) {
                    *peak
                } else {
                    w
                }
            }
        }
    }
    fn iter(&self) -> impl ExactSizeIterator<Item = u64> + '_ {
        (0..self.len()).map(|i| self.weight(i))
    }
    fn total(&self) -> u128 {
        match self {
            Self::Equal(n) => *n as u128,
            Self::Fixed(f) => f.ends.last().copied().unwrap_or_default(),
            _ => self.iter().map(u128::from).sum(),
        }
    }
}

pub(crate) fn resolve_union_weights<'a>(
    weighting: UnionWeighting,
    fixed: &'a FixedWeights,
    count: usize,
    promoted: &'a [bool],
    size: impl Fn(usize) -> usize,
) -> UnionWeights<'a> {
    match weighting {
        UnionWeighting::Equal => {
            assert!(
                fixed.ends.is_empty(),
                "equal union weighting does not accept explicit weights"
            );
            UnionWeights::Equal(count)
        }
        UnionWeighting::Fixed => {
            assert_eq!(
                fixed.ends.len(),
                count,
                "fixed union weight count must match child count"
            );
            assert!(
                fixed.enabled() != 0,
                "fixed union weights need at least one positive weight"
            );
            if promoted.is_empty() {
                UnionWeights::Fixed(fixed)
            } else {
                let peak = (0..count).map(|i| fixed.weight(i)).max().unwrap();
                UnionWeights::Promoted {
                    fixed,
                    lanes: promoted,
                    peak,
                }
            }
        }
        UnionWeighting::CandidateCount => {
            assert!(
                fixed.ends.is_empty(),
                "candidate_count union weighting does not accept explicit weights"
            );
            UnionWeights::Owned(
                (0..count)
                    .map(|i| u64::try_from(size(i)).unwrap_or(u64::MAX))
                    .collect(),
            )
        }
    }
}

pub(crate) mod productivity;
mod scheduler;
pub(crate) use scheduler::UnionScheduler;

#[derive(Default)]
struct UnionDiscovery {
    // Child zero initially emits the global IDs themselves. Only store
    // mappings from the first divergence onward, even if IDs later realign.
    identity_prefix: usize,
    suffix: Vec<(usize, CandidateId)>,
}

impl UnionDiscovery {
    fn push(&mut self, cursor_index: usize, child_index: CandidateId) -> CandidateId {
        let global_id = CandidateId::new(self.identity_prefix + self.suffix.len());
        if cursor_index == 0 && self.suffix.is_empty() && child_index == global_id {
            self.identity_prefix += 1;
        } else {
            self.suffix.push((cursor_index, child_index));
        }
        global_id
    }

    fn resolve(&self, id: CandidateId) -> Option<(usize, CandidateId)> {
        if id.index() < self.identity_prefix {
            Some((0, id))
        } else {
            self.suffix.get(id.index() - self.identity_prefix).copied()
        }
    }
}

pub(crate) struct VecUnionMoveCursor<S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
    C: MoveCursor<S, M>,
{
    cursors: Vec<C>,
    scheduler: UnionScheduler<'static>,
    discovered: UnionDiscovery,
    _phantom: PhantomData<(fn() -> S, fn() -> M)>,
}

impl<S, M, C> VecUnionMoveCursor<S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
    C: MoveCursor<S, M>,
{
    pub(crate) fn new(
        cursors: Vec<C>,
        selection_order: UnionSelectionOrder,
        context: MoveStreamContext,
        weights: impl Into<UnionWeights<'static>>,
    ) -> Self {
        Self {
            scheduler: UnionScheduler::new(cursors.len(), selection_order, context, weights),
            cursors,
            discovered: UnionDiscovery::default(),
            _phantom: PhantomData,
        }
    }

    pub(crate) fn has_issued_ids(&self) -> bool {
        self.discovered.identity_prefix != 0 || !self.discovered.suffix.is_empty()
    }

    pub(crate) fn child_cursors_mut(&mut self) -> &mut [C] {
        &mut self.cursors
    }

    /// Reuses `pool`'s capacity for the discovered-candidate table.
    pub(crate) fn with_discovered_pool(mut self, mut pool: Vec<(usize, CandidateId)>) -> Self {
        pool.clear();
        self.discovered.suffix = pool;
        self
    }

    /// Hands the discovered-candidate table back, emptied, for the next open.
    pub(crate) fn take_discovered_pool(&mut self) -> Vec<(usize, CandidateId)> {
        let mut pool = std::mem::take(&mut self.discovered.suffix);
        pool.clear();
        pool
    }

    /// Immediately consumed candidates need no union ID or discovery entry.
    pub(crate) fn pull_slot<W: crate::stats::choice::Observe>(
        &mut self,
        work: &mut W,
        mut pull: impl FnMut(&mut C, &mut W) -> Option<M>,
    ) -> Option<M> {
        let (_, mov) = UnionScheduler::next_in(
            &mut self.scheduler,
            |scheduler| scheduler,
            self.cursors.len(),
            0,
            &mut crate::stats::choice::ControlOnly(work),
            |_, index, control| pull(&mut self.cursors[index], control.0),
        )?;
        Some(mov)
    }

    fn push_discovered(&mut self, cursor_index: usize, child_index: CandidateId) -> CandidateId {
        let global_id = self.discovered.push(cursor_index, child_index);
        debug_assert!(
            self.cursors[cursor_index].candidate(child_index).is_some(),
            "vec union candidate must remain valid"
        );
        global_id
    }
}

impl<S, M, C> MoveCursor<S, M> for VecUnionMoveCursor<S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
    C: MoveCursor<S, M>,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        let cursor_count = self.cursors.len();
        let (cursor_index, child_index) = self.scheduler.next_child(cursor_count, |index| {
            self.cursors[index].next_candidate(solution)
        })?;
        Some(self.push_discovered(cursor_index, child_index))
    }

    fn next_candidate_with_director<D: Director<S>>(
        &mut self,
        director: &mut D,
    ) -> Option<CandidateId> {
        let cursor_count = self.cursors.len();
        let (cursor_index, child_index) = self.scheduler.next_child(cursor_count, |index| {
            self.cursors[index].next_candidate_with_director(director)
        })?;
        Some(self.push_discovered(cursor_index, child_index))
    }

    fn candidate(&self, index: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        let (cursor_index, child_index) = self.discovered.resolve(index)?;
        self.cursors[cursor_index].candidate(child_index)
    }

    fn take_candidate(&mut self, index: CandidateId) -> M {
        let (cursor_index, child_index) = self
            .discovered
            .resolve(index)
            .expect("unknown union candidate");
        self.cursors[cursor_index].take_candidate(child_index)
    }

    fn apply_owned_candidate<D: Director<S>>(
        &mut self,
        index: CandidateId,
        score_director: &mut D,
    ) {
        let (cursor_index, child_index) = self
            .discovered
            .resolve(index)
            .expect("unknown union candidate");
        self.cursors[cursor_index].apply_owned_candidate(child_index, score_director);
    }

    fn release_candidate(&mut self, index: CandidateId) -> bool {
        let Some((cursor_index, child_index)) = self.discovered.resolve(index) else {
            return false;
        };
        self.cursors[cursor_index].release_candidate(child_index)
    }

    fn selector_index(&self, index: CandidateId) -> Option<usize> {
        self.discovered
            .resolve(index)
            .map(|(cursor_index, _)| cursor_index)
    }
}

/// Resource-aware facade over the canonical [`UnionScheduler`].
///
/// This deliberately shares no ordering implementation with a second union
/// cursor. It differs from [`VecUnionMoveCursor`] only in how the selected
/// child is asked for its next candidate: a caller-owned solve resource is
/// lent at that exact reachable pull boundary.
pub(crate) struct ResourceVecUnionMoveCursor<S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
{
    cursors: Vec<C>,
    scheduler: UnionScheduler<'static>,
    discovered: UnionDiscovery,
    _phantom: PhantomData<(fn() -> S, fn() -> M)>,
}

impl<S, M, C> ResourceVecUnionMoveCursor<S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
{
    pub(crate) fn new(
        cursors: Vec<C>,
        selection_order: UnionSelectionOrder,
        context: MoveStreamContext,
        weights: impl Into<UnionWeights<'static>>,
    ) -> Self {
        Self {
            scheduler: UnionScheduler::new(cursors.len(), selection_order, context, weights),
            cursors,
            discovered: UnionDiscovery::default(),
            _phantom: PhantomData,
        }
    }
}

impl<S, M, C> ResourceVecUnionMoveCursor<S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
{
    pub(crate) fn child_cursors_mut(&mut self) -> &mut [C] {
        &mut self.cursors
    }

    /// Reuses `pool`'s capacity for the discovered-candidate table.
    pub(crate) fn with_discovered_pool(mut self, mut pool: Vec<(usize, CandidateId)>) -> Self {
        pool.clear();
        self.discovered.suffix = pool;
        self
    }

    /// Hands the discovered-candidate table back, emptied, for the next open.
    pub(crate) fn take_discovered_pool(&mut self) -> Vec<(usize, CandidateId)> {
        let mut pool = std::mem::take(&mut self.discovered.suffix);
        pool.clear();
        pool
    }
}

impl<S, M, C, Resources> ResourceMoveCursor<S, M, Resources> for ResourceVecUnionMoveCursor<S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    fn next_candidate_with_resources<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut Resources,
    ) -> Option<CandidateId> {
        self.pull_observed(director, resources, &mut ())
    }

    fn pull_observed<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut Resources,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        let cursor_count = self.cursors.len();
        let node = work.ledger().map_or(0, |w| w.node);
        let (cursor_index, child_index) =
            self.scheduler
                .next_observed(cursor_count, node, work, |index, work| {
                    if let Some(w) = work.ledger() {
                        w.leaf = index;
                    }
                    self.cursors[index].pull_observed(director, resources, work)
                })?;
        let global_id = self.discovered.push(cursor_index, child_index);
        debug_assert!(
            self.cursors[cursor_index].candidate(child_index).is_some(),
            "resource union candidate must remain valid"
        );
        Some(global_id)
    }

    fn candidate(&self, index: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        let (cursor_index, child_index) = self.discovered.resolve(index)?;
        self.cursors[cursor_index].candidate(child_index)
    }

    fn take_candidate(&mut self, index: CandidateId) -> M {
        let (cursor_index, child_index) = self
            .discovered
            .resolve(index)
            .expect("unknown union candidate");
        self.cursors[cursor_index].take_candidate(child_index)
    }

    fn apply_owned_candidate<D: Director<S>>(
        &mut self,
        index: CandidateId,
        score_director: &mut D,
    ) {
        let (cursor_index, child_index) = self
            .discovered
            .resolve(index)
            .expect("unknown union candidate");
        self.cursors[cursor_index].apply_owned_candidate(child_index, score_director);
    }

    fn release_candidate(&mut self, index: CandidateId) -> bool {
        let Some((cursor_index, child_index)) = self.discovered.resolve(index) else {
            return false;
        };
        self.cursors[cursor_index].release_candidate(child_index)
    }

    fn selector_index(&self, index: CandidateId) -> Option<usize> {
        self.discovered
            .resolve(index)
            .map(|(cursor_index, _)| cursor_index)
    }
}

#[cfg(test)]
#[path = "vec_union/tests.rs"]
mod tests;
