//! Frozen compiled local-search leaves and their retained stream state.

use std::fmt::{self, Debug};

use solverforge_config::{SelectionOrder, UnionSelectionOrder};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::context::{ProviderReasonArena, RuntimeProviderRegistry};
use crate::builder::selector::types::{ComposedFlat, StatefulComposedFlat};
use crate::builder::selector::GroupedScalarSelector;
use crate::builder::RuntimeCandidateMetricBinding;

use crate::heuristic::selector::decorator::ResourceVecUnionMoveCursor;
use crate::heuristic::selector::move_selector::{CandidateId, MoveSelector, MoveStreamContext};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::selector::scalar_neighborhood::{
    ScalarNeighborhoodLeaf, ScalarNeighborhoodStreamState,
};
use crate::phase::construction::grouped_scalar::ScalarAssignmentState;
use crate::phase::localsearch::CursorResources;
use crate::runtime::compiler::graph::CompiledProviderPlan;
use crate::runtime::provider_cursor::RuntimeProviderCursor;
use crate::runtime::provider_telemetry::ConflictRepairCounts;
use crate::stats::PhaseStats;

use super::super::{RuntimeListNeighborhoodLeaf, RuntimeListNeighborhoodStreamState};
use super::cursor::{RuntimeNeighborhoodFlatCursor, RuntimeNeighborhoodLeafCursor};
use super::r#move::RuntimeNeighborhoodMove;

/// The one resource owner for every compiled provider leaf in a solve.
///
/// The runner creates this once from the frozen graph. It survives all
/// sequential local-search phases and pause/resume; leaves and cursors only
/// borrow it at a scheduler-reached pull boundary. Conflict-repair outcomes
/// the provider cursors count wait here until the step flushes them.
pub(crate) struct ProviderExecutionResources<S>
where
    S: PlanningSolution,
{
    pub(super) registry: RuntimeProviderRegistry<S>,
    pub(super) reason_arena: ProviderReasonArena,
    pub(super) conflict_repair: ConflictRepairCounts,
}

impl<S> ProviderExecutionResources<S>
where
    S: PlanningSolution,
{
    pub(crate) fn new(registry: &RuntimeProviderRegistry<S>) -> Self {
        Self {
            registry: registry.clone(),
            reason_arena: ProviderReasonArena::default(),
            conflict_repair: ConflictRepairCounts::default(),
        }
    }
}

impl<S> CursorResources for ProviderExecutionResources<S>
where
    S: PlanningSolution,
{
    fn flush_step_telemetry(&mut self, stats: &mut PhaseStats) {
        self.conflict_repair.flush_into(stats);
    }
}

impl<S> Debug for ProviderExecutionResources<S>
where
    S: PlanningSolution,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderExecutionResources")
            .field("registry", &self.registry)
            .finish()
    }
}

/// One retained provider declaration. Its cursor is intentionally uninitialized
/// at tree-open time so an unreached child cannot observe registry work.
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
    Scalar(ScalarNeighborhoodLeaf<S>),
    List(RuntimeListNeighborhoodLeaf<S, V, DM, IDM>),
    Grouped(GroupedScalarSelector<S>),
    Provider(RuntimeProviderNeighborhoodLeaf),
}

pub(crate) enum RuntimeNeighborhoodLeafStreamState {
    Scalar(ScalarNeighborhoodStreamState),
    List(RuntimeListNeighborhoodStreamState),
    /// Solve-owned retained assignment base for one grouped-assignment leaf;
    /// `None` until the leaf's first bound open builds it. Boxed: the state is
    /// a cold inter-step container, not part of any single-variant layout.
    Grouped(Option<Box<ScalarAssignmentState>>),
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
            Self::Scalar(leaf) => {
                RuntimeNeighborhoodLeafStreamState::Scalar(leaf.new_stream_state())
            }
            Self::List(leaf) => RuntimeNeighborhoodLeafStreamState::List(leaf.new_stream_state()),
            Self::Grouped(_) => RuntimeNeighborhoodLeafStreamState::Grouped(None),
            Self::Provider(_) => RuntimeNeighborhoodLeafStreamState::Provider,
        }
    }

    fn open_cursor_with_stream_state<'a, D: Director<S>>(
        &'a self,
        stream_state: &mut RuntimeNeighborhoodLeafStreamState,
        score_director: &D,
        context: MoveStreamContext,
    ) -> RuntimeNeighborhoodLeafCursor<'a, S, V, DM, IDM> {
        match (self, stream_state) {
            (Self::Scalar(leaf), RuntimeNeighborhoodLeafStreamState::Scalar(state)) => {
                RuntimeNeighborhoodLeafCursor::scalar(leaf.open_cursor_with_stream_state(
                    state,
                    score_director,
                    context,
                ))
            }
            (Self::List(leaf), RuntimeNeighborhoodLeafStreamState::List(state)) => {
                RuntimeNeighborhoodLeafCursor::list(leaf.open_cursor_with_stream_state(
                    state,
                    score_director,
                    context,
                ))
            }
            (Self::Grouped(selector), RuntimeNeighborhoodLeafStreamState::Grouped(state)) => {
                RuntimeNeighborhoodLeafCursor::grouped(selector.open_cursor_with_retained_state(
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

    fn size<D: Director<S>>(&self, score_director: &D) -> usize {
        match self {
            Self::Scalar(leaf) => leaf.size(score_director),
            Self::List(leaf) => leaf.size(score_director),
            Self::Grouped(selector) => MoveSelector::size(selector, score_director),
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
    candidate_metric: Option<RuntimeCandidateMetricBinding<S>>,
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
        candidate_metric: Option<RuntimeCandidateMetricBinding<S>>,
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
            .field(
                "candidate_metric",
                &self.candidate_metric.as_ref().map(|metric| metric.name()),
            )
            .finish()
    }
}

/// Retained per-solve state of one compiled flat: every leaf's stream state
/// plus the candidate-ID tables its cursors reuse across steps.
pub(crate) struct RuntimeNeighborhoodFlatStreamState {
    pub(super) leaves: Vec<RuntimeNeighborhoodLeafStreamState>,
    pub(super) discovered: Vec<(usize, CandidateId)>,
    pub(super) positions: Vec<Vec<Option<usize>>>,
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

    fn size<D: Director<S>>(&self, score_director: &D) -> usize {
        self.leaves
            .iter()
            .map(|leaf| leaf.size(score_director))
            .sum()
    }

    fn validate_cursor<D: Director<S>>(&self, _score_director: &D) {}
}

impl<'a, S, V, DM, IDM>
    StatefulComposedFlat<
        'a,
        S,
        RuntimeNeighborhoodMove<'a, S, V, DM, IDM>,
        RuntimeNeighborhoodFlatStreamState,
        ProviderExecutionResources<S>,
    > for RuntimeNeighborhoodFlat<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'a,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'a,
{
    type Cursor = RuntimeNeighborhoodFlatCursor<'a, S, V, DM, IDM>;

    fn open_cursor_with_stream_state<D: Director<S>>(
        &'a self,
        stream_state: &mut RuntimeNeighborhoodFlatStreamState,
        _resources: &mut ProviderExecutionResources<S>,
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
                leaf.open_cursor_with_stream_state(state, score_director, candidate_context)
                    .with_position_pool(std::mem::take(positions))
            })
            .collect();
        RuntimeNeighborhoodFlatCursor::new(
            ResourceVecUnionMoveCursor::new(
                cursors,
                self.selection_order,
                context,
                vec![1; self.leaves.len()],
            )
            .with_discovered_pool(std::mem::take(&mut stream_state.discovered)),
            self.candidate_order,
            self.candidate_metric.clone(),
            candidate_context,
        )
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
    pub(super) fn next_candidate(
        &mut self,
        solution: &S,
        resources: &mut ProviderExecutionResources<S>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        let cursor = self.cursor.get_or_insert_with(|| {
            RuntimeProviderCursor::new(self.plan, self.context, self.require_hard_improvement)
        });
        cursor.next_candidate(
            solution,
            &resources.registry,
            &mut resources.reason_arena,
            &mut resources.conflict_repair,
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
