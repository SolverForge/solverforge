//! Frozen compiled local-search leaves and their retained stream state.

use std::fmt::{self, Debug};

use solverforge_config::{SelectionOrder, UnionSelectionOrder};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::context::{ProviderReasonArena, ProviderStorage};
use crate::builder::selector::types::{ComposedFlat, StatefulComposedFlat};
use crate::builder::selector::{AssignmentPool, GroupedScalarSelector};
use crate::builder::CandidateMetricId;

use crate::heuristic::selector::decorator::ResourceVecUnionMoveCursor;
use crate::heuristic::selector::list_kernel::{GroupStores, GroupWriters};
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidatePosition, MoveStreamContext,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::pillar_support::PillarRows;
use crate::heuristic::selector::scalar_neighborhood::{
    ScalarNeighborhoodLeaf, ScalarNeighborhoodStreamState,
};
use crate::heuristic::selector::snapshots::{SnapshotStore, SnapshotWriter};
use crate::runtime::compiler::{
    default_local_search::DefaultLocalSearchPlan, graph::CompiledProviderPlan, RepairDeclarations,
};
use crate::runtime::provider_cursor::RuntimeProviderCursor;
use crate::runtime::provider_telemetry::ConflictRepairCounts;

mod resources;

use super::super::{RuntimeListNeighborhoodLeaf, RuntimeListNeighborhoodStreamState};
use super::cursor::{RuntimeNeighborhoodFlatCursor, RuntimeNeighborhoodLeafCursor};
use super::r#move::RuntimeNeighborhoodMove;

/// Mutable state shared by successive phases and retained across pause/resume.
#[derive(Default)]
pub(crate) struct ProviderExecutionState {
    reason_arena: ProviderReasonArena,
    conflict_repair: ConflictRepairCounts,
    standalone: StepSnapshots,
}

#[derive(Default)]
pub(crate) struct StepSnapshots {
    pillars: SnapshotStore<PillarRows<usize>>,
    groups: GroupStores,
}

/// The owned handoff for a standalone compiled neighborhood.
pub(crate) struct ProviderExecutionResources<S, V, DM, IDM> {
    pub(crate) providers: ProviderStorage<S, V, DM, IDM>,
    pub(crate) state: ProviderExecutionState,
    pub(crate) config: solverforge_config::LocalSearchConfig,
    pub(crate) defaults: Option<DefaultLocalSearchPlan>,
}

impl<S, V, DM: Sync, IDM: Sync> crate::builder::selector::types::ResourceFamily
    for ProviderExecutionResources<S, V, DM, IDM>
{
    type View<'a>
        = ProviderPhase<'a, S, V, DM, IDM>
    where
        Self: 'a;
}

/// A phase lends frozen slots to moves independently of mutable pull state.
pub(crate) struct ProviderPhase<'a, S, V, DM, IDM> {
    providers: &'a ProviderStorage<S, V, DM, IDM>,
    reason_arena: &'a mut ProviderReasonArena,
    conflict_repair: &'a mut ConflictRepairCounts,
    pub(super) pillars: SnapshotWriter<'a, PillarRows<usize>>,
    pub(super) groups: GroupWriters<'a>,
    declarations: RepairDeclarations<'a>,
}

/// One retained provider declaration. Its cursor is intentionally uninitialized
/// at tree-open time so an unreached child cannot observe provider work.
pub(super) struct RuntimeProviderNeighborhoodLeaf {
    plan: CompiledProviderPlan,
    require_hard_improvement: bool,
}

impl RuntimeProviderNeighborhoodLeaf {
    pub(super) fn new(plan: CompiledProviderPlan, require_hard_improvement: bool) -> Self {
        Self {
            plan,
            require_hard_improvement,
        }
    }

    fn open_cursor<S: PlanningSolution + 'static, D: Director<S>>(
        &self,
        _score_director: &D,
        context: MoveStreamContext,
    ) -> RuntimeProviderNeighborhoodCursor<'_, S> {
        RuntimeProviderNeighborhoodCursor {
            plan: &self.plan,
            retaining: None,
            context,
            require_hard_improvement: self.require_hard_improvement,
            cursor: None,
        }
    }
}

impl Debug for RuntimeProviderNeighborhoodLeaf {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeProviderNeighborhoodLeaf")
            .field("plan", &self.plan)
            .field("require_hard_improvement", &self.require_hard_improvement)
            .finish()
    }
}

/// One compiled leaf. Scalar/list state is explicit; grouped selectors remain
/// the single retained native selector object, and providers keep no state
/// beyond the runner-owned resource.
#[allow(clippy::large_enum_variant)]
pub(crate) enum RuntimeNeighborhoodLeaf<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    Scalar(ScalarNeighborhoodLeaf<crate::builder::context::scalar_access::CompiledScalarSlot>),
    List(RuntimeListNeighborhoodLeaf<S, V, DM, IDM>),
    Grouped(GroupedScalarSelector),
    Provider(RuntimeProviderNeighborhoodLeaf),
}

pub(crate) enum RuntimeNeighborhoodLeafStreamState {
    Scalar(Option<ScalarNeighborhoodStreamState>),
    List(RuntimeListNeighborhoodStreamState),
    /// Solve-owned retained assignment base for one grouped-assignment leaf;
    /// unallocated until the first activated step closes.
    Grouped(AssignmentPool),
    Provider,
}

impl<S, V, DM, IDM> RuntimeNeighborhoodLeaf<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn new_stream_state(&self) -> RuntimeNeighborhoodLeafStreamState {
        match self {
            Self::Scalar(_) => RuntimeNeighborhoodLeafStreamState::Scalar(None),
            Self::List(leaf) => RuntimeNeighborhoodLeafStreamState::List(leaf.new_stream_state()),
            Self::Grouped(_) => RuntimeNeighborhoodLeafStreamState::Grouped(None),
            Self::Provider(_) => RuntimeNeighborhoodLeafStreamState::Provider,
        }
    }

    fn open_cursor_with_stream_state<'a, D: Director<S>>(
        &'a self,
        stream_state: &mut RuntimeNeighborhoodLeafStreamState,
        providers: &'a ProviderStorage<S, V, DM, IDM>,
        score_director: &D,
        context: MoveStreamContext,
    ) -> RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM> {
        match (self, stream_state) {
            (Self::Scalar(leaf), RuntimeNeighborhoodLeafStreamState::Scalar(state)) => {
                let leaf = leaf.bind(providers);
                let state = state.get_or_insert_with(|| leaf.new_stream_state());
                RuntimeNeighborhoodLeafCursor::scalar(leaf.open_cursor_with_stream_state(
                    state,
                    score_director,
                    context,
                ))
            }
            (Self::List(leaf), RuntimeNeighborhoodLeafStreamState::List(state)) => {
                RuntimeNeighborhoodLeafCursor::list(leaf.open_cursor_with_stream_state(
                    state,
                    providers,
                    score_director,
                    context,
                ))
            }
            (Self::Grouped(selector), RuntimeNeighborhoodLeafStreamState::Grouped(state)) => {
                RuntimeNeighborhoodLeafCursor::grouped(selector.open_group(
                    &providers.scalar_groups,
                    state,
                    score_director,
                    context,
                ))
            }
            (Self::Provider(leaf), RuntimeNeighborhoodLeafStreamState::Provider) => {
                RuntimeNeighborhoodLeafCursor::provider(leaf.open_cursor(score_director, context))
            }
            _ => panic!("compiled runtime neighborhood stream state must match its leaf"),
        }
    }

    fn size<D: Director<S>>(
        &self,
        providers: &ProviderStorage<S, V, DM, IDM>,
        score_director: &D,
    ) -> usize {
        match self {
            Self::Scalar(leaf) => leaf.bind(providers).size(score_director),
            Self::List(leaf) => leaf.size(providers, score_director),
            Self::Grouped(selector) => selector.size(&providers.scalar_groups, score_director),
            Self::Provider(_) => 0,
        }
    }
}

impl<S, V, DM, IDM> Debug for RuntimeNeighborhoodLeaf<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scalar(leaf) => formatter
                .debug_tuple("RuntimeNeighborhoodLeaf::Scalar")
                .field(leaf)
                .finish(),
            Self::List(leaf) => formatter
                .debug_tuple("RuntimeNeighborhoodLeaf::List")
                .field(leaf)
                .finish(),
            Self::Grouped(selector) => formatter
                .debug_tuple("RuntimeNeighborhoodLeaf::Grouped")
                .field(selector)
                .finish(),
            Self::Provider(leaf) => formatter
                .debug_tuple("RuntimeNeighborhoodLeaf::Provider")
                .field(leaf)
                .finish(),
        }
    }
}

/// A frozen flat declaration-order leaf set. Its one resource-aware union
/// cursor supplies the same canonical sequential/round-robin scheduler used
/// by ordinary selector unions; no compiled-specific scheduler exists.
pub(crate) struct RuntimeNeighborhoodFlat<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    leaves: Vec<RuntimeNeighborhoodLeaf<S, V, DM, IDM>>,
    selection_order: UnionSelectionOrder,
    candidate_order: SelectionOrder,
    candidate_metric: Option<CandidateMetricId>,
}

impl<S, V, DM, IDM> RuntimeNeighborhoodFlat<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn new(
        leaves: Vec<RuntimeNeighborhoodLeaf<S, V, DM, IDM>>,
        selection_order: UnionSelectionOrder,
        candidate_order: SelectionOrder,
        candidate_metric: Option<CandidateMetricId>,
    ) -> Self {
        assert!(
            !leaves.is_empty(),
            "compiled neighborhood flat must retain at least one frozen leaf"
        );
        Self {
            leaves,
            selection_order,
            candidate_order,
            candidate_metric,
        }
    }
}

impl<S, V, DM, IDM> Debug for RuntimeNeighborhoodFlat<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeNeighborhoodFlat")
            .field("leaves", &self.leaves)
            .field("selection_order", &self.selection_order)
            .field("candidate_order", &self.candidate_order)
            .field("candidate_metric", &self.candidate_metric)
            .finish()
    }
}

/// Retained per-solve state of one compiled flat: every leaf's stream state
/// plus the candidate-ID tables its cursors reuse across steps.
pub(crate) struct RuntimeNeighborhoodFlatStreamState {
    pub(super) leaves: Vec<RuntimeNeighborhoodLeafStreamState>,
    pub(super) discovered: Vec<(usize, CandidateId)>,
    pub(super) positions: Vec<Vec<CandidatePosition>>,
}

impl<S, V, DM, IDM> ComposedFlat<S, RuntimeNeighborhoodFlatStreamState>
    for RuntimeNeighborhoodFlat<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    fn family_counts(&self) -> Vec<usize> {
        self.leaves
            .iter()
            .map(|leaf| match leaf {
                RuntimeNeighborhoodLeaf::Grouped(selector) => selector.family_count(),
                _ => 0,
            })
            .collect()
    }

    fn new_stream_state(&self) -> RuntimeNeighborhoodFlatStreamState {
        RuntimeNeighborhoodFlatStreamState {
            leaves: self
                .leaves
                .iter()
                .map(RuntimeNeighborhoodLeaf::new_stream_state)
                .collect(),
            discovered: Vec::new(),
            positions: self.leaves.iter().map(|_| Vec::new()).collect(),
        }
    }

    fn validate_cursor<D: Director<S>>(&self, _score_director: &D) {}
}

impl<'a, S, V, DM, IDM>
    StatefulComposedFlat<
        'a,
        S,
        RuntimeNeighborhoodMove<'a, S, V, DM, IDM>,
        RuntimeNeighborhoodFlatStreamState,
        ProviderPhase<'a, S, V, DM, IDM>,
    > for RuntimeNeighborhoodFlat<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'a,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'a,
{
    type Cursor = RuntimeNeighborhoodFlatCursor<'a, S, V, DM, IDM>;

    fn size<D: Director<S>>(
        &self,
        resources: &ProviderPhase<'a, S, V, DM, IDM>,
        score_director: &D,
    ) -> usize {
        self.leaves
            .iter()
            .map(|leaf| leaf.size(resources.providers, score_director))
            .sum()
    }

    fn open_cursor_with_stream_state<D: Director<S>>(
        &'a self,
        stream_state: &mut RuntimeNeighborhoodFlatStreamState,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
        score_director: &D,
        context: MoveStreamContext,
    ) -> Self::Cursor {
        assert_eq!(
            stream_state.leaves.len(),
            self.leaves.len(),
            "compiled neighborhood state must match frozen leaves"
        );
        let candidate_context = context.with_selection_order(self.candidate_order);
        let cursors = self
            .leaves
            .iter()
            .zip(stream_state.leaves.iter_mut())
            .zip(stream_state.positions.iter_mut())
            .map(|((leaf, state), positions)| {
                leaf.open_cursor_with_stream_state(
                    state,
                    resources.providers,
                    score_director,
                    candidate_context,
                )
                .with_position_pool(std::mem::take(positions))
            })
            .collect();
        RuntimeNeighborhoodFlatCursor::new(
            ResourceVecUnionMoveCursor::new(
                cursors,
                self.selection_order,
                context,
                crate::heuristic::selector::decorator::vec_union::UnionWeights::Equal(
                    self.leaves.len(),
                ),
            )
            .with_discovered_pool(std::mem::take(&mut stream_state.discovered)),
            self.candidate_order,
            self.candidate_metric
                .map(|id| resources.providers.candidate_metrics.binding(id)),
            candidate_context,
        )
    }

    fn exchange_openings(
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
        pool: &mut Option<Box<crate::builder::selector::types::OpeningPool<PillarRows<usize>>>>,
        groups: &mut crate::heuristic::selector::list_kernel::GroupPools,
        flat: Option<usize>,
    ) {
        resources.pillars.exchange(pool, flat);
        resources.groups.exchange(groups, flat);
    }

    fn retain(
        cursor: &mut Self::Cursor,
        id: CandidateId,
        slot: usize,
    ) -> (RuntimeNeighborhoodMove<'a, S, V, DM, IDM>, bool) {
        cursor.retain(id, slot)
    }
    fn reclaim_cursor_state<const ROW_CLOSE: bool>(
        cursor: &mut Self::Cursor,
        stream_state: &mut RuntimeNeighborhoodFlatStreamState,
    ) {
        cursor.reclaim_pooled::<ROW_CLOSE>(stream_state);
    }
}

/// Lazy provider child cursor. It captures only an immutable plan reference
/// and creates the provider cursor only when the scheduler reaches this child.
/// The activation solution is lent at that pull boundary.
pub(super) struct RuntimeProviderNeighborhoodCursor<'a, S>
where
    S: PlanningSolution + Clone + 'static,
{
    plan: &'a CompiledProviderPlan,

    context: MoveStreamContext,
    require_hard_improvement: bool,
    pub(super) retaining: Option<usize>,
    cursor: Option<RuntimeProviderCursor<'a, S>>,
}

impl<'a, S> RuntimeProviderNeighborhoodCursor<'a, S>
where
    S: PlanningSolution + Clone + 'static,
{
    pub(super) fn next_candidate<V, DM, IDM>(
        &mut self,
        solution: &S,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        let cursor = self.cursor.get_or_insert_with(|| {
            RuntimeProviderCursor::new(
                self.plan,
                resources.declarations.constraints(self.plan),
                self.context,
                self.require_hard_improvement,
            )
        });
        cursor.next_candidate(
            solution,
            resources.providers,
            resources.reason_arena,
            resources.conflict_repair,
            work,
        )
    }

    pub(super) fn source(&self, id: CandidateId) -> Option<CandidateId> {
        self.cursor.as_ref()?.source(id)
    }
    pub(super) fn cursor_mut(&mut self) -> &mut RuntimeProviderCursor<'a, S> {
        self.cursor
            .as_mut()
            .expect("provider candidate access requires an activated provider cursor")
    }
}
