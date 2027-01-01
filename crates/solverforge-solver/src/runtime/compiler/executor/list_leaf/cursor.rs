//! One streamed cursor for every compiled runtime list neighborhood.

pub(super) mod groups;
mod precedence;
mod probe;
#[cfg(test)]
mod retained;
mod slot;

use std::fmt;

use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use solverforge_config::{SelectionOrder, UnionSelectionOrder};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::context::list_access::ListAccess;
use crate::heuristic::selector::decorator::VecUnionMoveCursor;
use crate::heuristic::selector::list_kernel::GroupWriters;
use crate::heuristic::selector::move_selector::MoveStreamContext;
#[cfg(test)]
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidatePosition, CandidateStore, MoveCandidateRef, MoveCursor,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::seed::scoped_seed;

use self::slot::{open_slot_cursor, RuntimeListSlotCursor};
use super::spec::{RuntimeListNeighborhoodPlan, RuntimeListNeighborhoodSpec};
use super::RuntimeListMove;

/// A compiled list leaf ready to open a per-step cursor.
pub(crate) struct RuntimeListNeighborhoodSelector<S, V, DM, IDM> {
    plan: RuntimeListNeighborhoodPlan<S, V, DM, IDM>,
}

impl<S, V, DM, IDM> RuntimeListNeighborhoodSelector<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(crate) fn new(plan: RuntimeListNeighborhoodPlan<S, V, DM, IDM>) -> Self {
        Self { plan }
    }

    pub(crate) fn plan(&self) -> &RuntimeListNeighborhoodPlan<S, V, DM, IDM> {
        &self.plan
    }

    /// Creates the leaf's mutable per-solve stream state. The compiled plan
    /// and cursor factory remain immutable; only ruin RNG progression lives
    /// in this object owned by the generic composed execution.
    pub(crate) fn new_stream_state(&self) -> RuntimeListNeighborhoodStreamState {
        RuntimeListNeighborhoodStreamState::new(&self.plan)
    }

    /// Opens through the state-owning composition boundary. The returned
    /// cursor owns derived ruin seeds and generated candidates, so it never
    /// borrows `stream_state` after this call returns.
    pub(crate) fn open_cursor_with_stream_state<'a, D: Director<S>>(
        &'a self,
        stream_state: &mut RuntimeListNeighborhoodStreamState,
        providers: &'a crate::builder::context::ProviderStorage<S, V, DM, IDM>,
        score_director: &D,
        context: MoveStreamContext,
    ) -> RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM> {
        let mut pending = Vec::new();
        #[cfg(test)]
        let pools = &mut stream_state.slot_positions;
        let ruin_rngs = &mut stream_state.ruin_rngs;
        assert_eq!(
            stream_state.slot_count,
            self.plan.slots.len(),
            "list stream state must belong to its frozen leaf"
        );
        let ruin = matches!(self.plan.spec, RuntimeListNeighborhoodSpec::Ruin { .. });
        assert_eq!(
            ruin_rngs.len(),
            if ruin { stream_state.slot_count } else { 0 },
            "list ruin stream state must belong to its frozen leaf"
        );
        let slot_cursors = self
            .plan
            .slots
            .iter()
            .enumerate()
            .map(|(slot_index, access)| {
                let slot = access.bind(providers);
                let ruin_seed = ruin_rngs.get_mut(slot_index).map(|rng| {
                    let seed =
                        rng.random::<u64>() ^ context.offset_seed(0x7157_8011_C0DE_0001) as u64;
                    #[cfg(test)]
                    crate::stats::choice::TURN_TRACE.with_borrow_mut(|trace| {
                        if let Some(t) = trace {
                            t.seeds.push(seed);
                        }
                    });
                    seed
                });
                // Draw once at open, but defer scans until the pull has live control.
                if ruin_seed.is_some()
                    || matches!(
                        self.plan.spec,
                        RuntimeListNeighborhoodSpec::GroupChange { .. }
                            | RuntimeListNeighborhoodSpec::GroupSwap
                    )
                    || (self.plan.spec.uses_route_graph()
                        && slot.precedence_policy().has_successors())
                {
                    pending.push(PendingSlot {
                        selector: self,
                        providers,
                        context,
                        ruin_seed,
                        index: slot_index,
                        #[cfg(test)]
                        positions: pools
                            .get_mut(slot_index)
                            .map(std::mem::take)
                            .unwrap_or_default(),
                    });
                    return RuntimeListSlotCursor::Empty;
                }
                open_slot_cursor(
                    self.plan.spec,
                    slot,
                    score_director.working_solution(),
                    context,
                    &self.plan.kopt_patterns,
                    None,
                    None,
                )
            })
            .collect::<Vec<_>>();
        #[cfg(test)]
        let mut slot_cursors = slot_cursors;
        #[cfg(test)]
        for (cursor, positions) in slot_cursors.iter_mut().zip(pools) {
            if let Some(store) = cursor.store_mut() {
                *store = CandidateStore::with_position_pool(std::mem::take(positions));
            }
        }
        let slot_count = slot_cursors.len();
        let selection_order = match context.selection_order() {
            SelectionOrder::Random | SelectionOrder::Shuffled => {
                UnionSelectionOrder::StratifiedRandom
            }
            SelectionOrder::Original | SelectionOrder::Sorted | SelectionOrder::Probabilistic => {
                UnionSelectionOrder::Sequential
            }
        };
        pending.reverse();
        let inner = VecUnionMoveCursor::new(
            slot_cursors,
            selection_order,
            context,
            crate::heuristic::selector::decorator::vec_union::UnionWeights::Equal(slot_count),
        );
        #[cfg(test)]
        let inner = inner.with_discovered_pool(std::mem::take(&mut stream_state.discovered));
        RuntimeListNeighborhoodCursor { pending, inner }
    }
}

/// The only mutable state for one immutable compiled list leaf during a
/// solve. It is created once by the composed execution, not kept behind
/// interior mutability on the selector definition.
pub(crate) struct RuntimeListNeighborhoodStreamState {
    ruin_rngs: Vec<SmallRng>,
    slot_count: usize,
    /// Each slot kernel's candidate-ID table, handed back when the step's
    /// cursor closes so the next step's kernel does not regrow it.
    #[cfg(test)]
    slot_positions: Vec<Vec<CandidatePosition>>,
    /// The slot union's discovered-candidate table, likewise.
    #[cfg(test)]
    discovered: Vec<(usize, CandidateId)>,
}

impl RuntimeListNeighborhoodStreamState {
    fn new<S, V, DM, IDM>(plan: &RuntimeListNeighborhoodPlan<S, V, DM, IDM>) -> Self
    where
        S: PlanningSolution + Clone + Send + Sync + 'static,
        V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
        DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
        IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    {
        let ruin_rngs = match plan.spec {
            RuntimeListNeighborhoodSpec::Ruin { .. } => plan
                .slots
                .iter()
                .map(|slot| {
                    let seed = scoped_seed(
                        plan.random_seed,
                        slot.descriptor_index,
                        slot.variable_name,
                        "list_ruin_move_selector",
                    );
                    match seed {
                        Some(seed) => SmallRng::seed_from_u64(seed),
                        None => SmallRng::from_rng(&mut rand::rng()),
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            ruin_rngs,
            slot_count: plan.slots.len(),
            #[cfg(test)]
            slot_positions: Vec::new(),
            #[cfg(test)]
            discovered: Vec::new(),
        }
    }
}

impl fmt::Debug for RuntimeListNeighborhoodStreamState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeListNeighborhoodStreamState")
            .field("ruin_stream_count", &self.ruin_rngs.len())
            .finish()
    }
}

impl<S, V, DM, IDM> fmt::Debug for RuntimeListNeighborhoodSelector<S, V, DM, IDM>
where
    S: PlanningSolution,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeListNeighborhoodSelector")
            .field("kind", &self.plan.kind())
            .field("slot_count", &self.plan.slots().len())
            .finish_non_exhaustive()
    }
}

impl<S, V, DM, IDM> RuntimeListNeighborhoodSelector<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(crate) fn open_cursor<'a, D: Director<S>>(
        &'a self,
        providers: &'a crate::builder::context::ProviderStorage<S, V, DM, IDM>,
        score_director: &D,
    ) -> RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM> {
        self.open_cursor_with_context(providers, score_director, MoveStreamContext::default())
    }

    pub(crate) fn open_cursor_with_context<'a, D: Director<S>>(
        &'a self,
        providers: &'a crate::builder::context::ProviderStorage<S, V, DM, IDM>,
        score_director: &D,
        context: MoveStreamContext,
    ) -> RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM> {
        if matches!(self.plan.spec, RuntimeListNeighborhoodSpec::Ruin { .. }) {
            panic!(
                "runtime list ruin leaves must be opened through their persistent composed stream state"
            );
        }
        let mut stream_state = self.new_stream_state();
        self.open_cursor_with_stream_state(&mut stream_state, providers, score_director, context)
    }

    pub(crate) fn size<D: Director<S>>(
        &self,
        providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
        score_director: &D,
    ) -> usize {
        match self.plan.spec {
            RuntimeListNeighborhoodSpec::Ruin { moves_per_step, .. } => self
                .plan
                .slots
                .iter()
                .filter(|access| {
                    access
                        .bind(providers)
                        .entity_count(score_director.working_solution())
                        > 0
                })
                .count()
                .saturating_mul(moves_per_step),
            RuntimeListNeighborhoodSpec::GroupChange { .. }
            | RuntimeListNeighborhoodSpec::GroupSwap => {
                let mut cursor = self.open_cursor(providers, score_director);
                cursor
                    .prepare(score_director.working_solution(), &mut ())
                    .expect("uninterrupted sizing");
                cursor
                    .inner
                    .child_cursors_mut()
                    .iter_mut()
                    .map(|slot| match slot {
                        RuntimeListSlotCursor::GroupChange(cursor) => cursor.remaining_count(),
                        RuntimeListSlotCursor::GroupSwap(cursor) => cursor.remaining_count(),
                        RuntimeListSlotCursor::Empty => 0,
                        _ => unreachable!("group leaves only open group cursors"),
                    })
                    .sum()
            }
            _ => {
                let solution = score_director.working_solution();
                let mut cursor = self.open_cursor(providers, score_director);
                let mut count = 0;
                let mut stores = crate::heuristic::selector::list_kernel::GroupStores::default();
                let mut writers = stores.writer();
                while cursor
                    .pull_with_timing(solution, &mut (), |_| None, &mut writers)
                    .is_some()
                {
                    count += 1;
                }
                count
            }
        }
    }
}

struct PendingSlot<'a, S, V, DM, IDM> {
    providers: &'a crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    selector: &'a RuntimeListNeighborhoodSelector<S, V, DM, IDM>,
    context: MoveStreamContext,
    index: usize,
    ruin_seed: Option<u64>,
    #[cfg(test)]
    positions: Vec<CandidatePosition>,
}

/// Canonical union boundary for the streamed per-slot state machines.
pub(crate) struct RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pending: Vec<PendingSlot<'a, S, V, DM, IDM>>,
    inner: VecUnionMoveCursor<
        S,
        RuntimeListMove<'a, S, V, DM, IDM>,
        RuntimeListSlotCursor<'a, S, V, DM, IDM>,
    >,
}

impl<'a, S, V, DM, IDM> RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    // Finish slot inputs before drawing a union turn. A cancelled slot remains
    // pending; completed siblings retain their graphs and candidate pools.
    fn prepare(
        &mut self,
        solution: &S,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<()> {
        while let Some(pending) = self.pending.last_mut() {
            let selector = pending.selector;
            let index = pending.index;
            let slot = selector.plan.slots[index].bind(pending.providers);
            let cursor = slot::open_pending(
                selector.plan.spec,
                slot,
                solution,
                pending.context,
                &selector.plan.kopt_patterns,
                pending.ruin_seed,
                work,
            )?;
            #[cfg(test)]
            let mut cursor = cursor;
            #[cfg(test)]
            if let Some(store) = cursor.store_mut() {
                *store = CandidateStore::with_position_pool(std::mem::take(&mut pending.positions));
            }
            self.inner.child_cursors_mut()[index] = cursor;
            self.pending.pop();
        }
        Some(())
    }

    #[cfg(test)]
    pub(crate) fn pull_move(
        &mut self,
        solution: &S,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<RuntimeListMove<'a, S, V, DM, IDM>> {
        self.pull_with_timing(solution, work, |_| None, &mut GroupWriters::empty())
    }

    pub(crate) fn pull_with_timing<'d>(
        &mut self,
        solution: &S,
        work: &mut impl crate::stats::choice::Observe,
        timing: impl Fn(usize) -> Option<solverforge_scoring::PrecedenceTiming<'d>>,
        writers: &mut GroupWriters<'a>,
    ) -> Option<RuntimeListMove<'a, S, V, DM, IDM>> {
        self.prepare(solution, work)?;
        self.inner.pull_slot(work, |slot, work| {
            slot.pull(solution, work, &timing, writers)
        })
    }
}
