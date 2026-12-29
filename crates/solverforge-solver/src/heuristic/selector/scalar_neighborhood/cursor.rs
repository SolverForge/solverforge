mod change;
mod pillar;
mod ruin;
mod scan;
mod swap;
use crate::stats::choice::Observe;
use scan::Scan;

use std::fmt;

use rand::rngs::SmallRng;
use rand::SeedableRng;
use solverforge_config::MoveSelectorConfig;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::builder::RuntimeScalarSlot;
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor, MoveStreamContext,
};
use crate::heuristic::selector::seed::scoped_seed;

use super::r#move::RuntimeScalarMove;
use super::spec::{
    RuntimeScalarRecipe, ScalarNeighborhoodBindingError, ScalarNeighborhoodKind,
    ScalarNeighborhoodSpec,
};

use change::{ChangeCursor, NearbyChangeCursor};
use pillar::{PillarChangeCursor, PillarSwapCursor};
use ruin::{RuinRecreateCursor, Stream};
use swap::{NearbySwapCursor, SwapCursor};

/// One frozen scalar leaf. The generic composed tree owns composition and
/// per-solve state; this type only opens one family cursor for one slot.
pub(crate) struct ScalarNeighborhoodLeaf<S> {
    spec: ScalarNeighborhoodSpec,
    slot: RuntimeScalarSlot<S>,
    random_seed: Option<u64>,
    automatic_plan: bool,
}

impl<S> ScalarNeighborhoodLeaf<S>
where
    S: PlanningSolution,
{
    pub(crate) fn new(
        kind: ScalarNeighborhoodKind,
        config: &MoveSelectorConfig,
        slot: RuntimeScalarSlot<S>,
        random_seed: Option<u64>,
    ) -> Result<Self, ScalarNeighborhoodBindingError> {
        let spec = ScalarNeighborhoodSpec::from_config(kind, config)?;
        Self::from_spec(spec, slot, random_seed)
    }

    pub(crate) fn from_spec(
        spec: ScalarNeighborhoodSpec,
        slot: RuntimeScalarSlot<S>,
        random_seed: Option<u64>,
    ) -> Result<Self, ScalarNeighborhoodBindingError> {
        ScalarNeighborhoodBindingError::validate_slot(spec.kind(), &slot)?;
        Ok(Self {
            spec,
            slot,
            random_seed,
            automatic_plan: false,
        })
    }

    pub(crate) fn with_automatic_plan(mut self, automatic: bool) -> Self {
        self.automatic_plan = automatic;
        self
    }

    pub(crate) fn new_stream_state(&self) -> ScalarNeighborhoodStreamState {
        match self.spec {
            ScalarNeighborhoodSpec::RuinRecreate { .. } => ScalarNeighborhoodStreamState::Ruin(
                ScalarRuinStreamState::new(self.random_seed, &self.slot),
            ),
            _ => ScalarNeighborhoodStreamState::Stateless,
        }
    }

    pub(crate) fn open_cursor_with_stream_state<D>(
        &self,
        state: &mut ScalarNeighborhoodStreamState,
        director: &D,
        context: MoveStreamContext,
    ) -> RuntimeScalarNeighborhoodCursor<'_, S>
    where
        D: Director<S>,
        S::Score: Score,
    {
        let solution = director.working_solution();
        let state = match self.spec {
            ScalarNeighborhoodSpec::RuinRecreate { .. } => {
                let ScalarNeighborhoodStreamState::Ruin(stream) = state else {
                    panic!("ruin/recreate scalar leaf requires its matching mutable stream state");
                };
                RuntimeScalarCursorState::RuinRecreate(RuinRecreateCursor::new(
                    self,
                    stream,
                    self.slot.entity_count(solution),
                    context,
                ))
            }
            _ => RuntimeScalarCursorState::Pending(
                self,
                context,
                match (&self.spec, &self.slot) {
                    (ScalarNeighborhoodSpec::Swap, RuntimeScalarSlot::Static(slot)) => {
                        Some(swap::StaticSwapLegality::of(&slot.value_source, solution))
                    }
                    _ => None,
                },
            ),
        };
        RuntimeScalarNeighborhoodCursor {
            store: CandidateStore::new(),
            state,
        }
    }
}

impl<S> fmt::Debug for ScalarNeighborhoodLeaf<S>
where
    S: PlanningSolution,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScalarNeighborhoodLeaf")
            .field("kind", &self.spec.kind())
            .field("slot", &self.slot.id())
            .finish()
    }
}

impl<S> ScalarNeighborhoodLeaf<S>
where
    S: PlanningSolution,
    S::Score: Score,
{
    pub(crate) fn open_cursor<D: Director<S>>(
        &self,
        director: &D,
    ) -> RuntimeScalarNeighborhoodCursor<'_, S> {
        self.open_cursor_with_context(director, MoveStreamContext::default())
    }

    pub(crate) fn open_cursor_with_context<'a, D: Director<S>>(
        &'a self,
        director: &D,
        context: MoveStreamContext,
    ) -> RuntimeScalarNeighborhoodCursor<'a, S> {
        if matches!(self.spec, ScalarNeighborhoodSpec::RuinRecreate { .. }) {
            panic!(
                "ruin/recreate scalar leaves must be opened through their persistent composed stream state"
            );
        }
        let mut state = Self::new_stream_state(self);
        Self::open_cursor_with_stream_state(self, &mut state, director, context)
    }

    pub(crate) fn size<D: Director<S>>(&self, director: &D) -> usize {
        match self.spec {
            ScalarNeighborhoodSpec::RuinRecreate { moves_per_step, .. } => {
                usize::from(self.slot.entity_count(director.working_solution()) > 0)
                    .saturating_mul(moves_per_step)
            }
            _ => {
                let solution = director.working_solution();
                let mut cursor = self.open_cursor(director);
                let mut count = 0;
                while cursor.next_candidate(solution).is_some() {
                    count += 1;
                }
                count
            }
        }
    }
}

/// Solve-owned random stream for exactly one ruin/recreate leaf.
pub(crate) struct ScalarRuinStreamState {
    stream: Option<Box<Stream>>,
}

impl ScalarRuinStreamState {
    fn new<S>(random_seed: Option<u64>, slot: &RuntimeScalarSlot<S>) -> Self {
        let rng = match scoped_seed(
            random_seed,
            slot.descriptor_index(),
            slot.variable_name(),
            "scalar_ruin_recreate_move_selector",
        ) {
            Some(seed) => SmallRng::seed_from_u64(seed),
            None => SmallRng::from_rng(&mut rand::rng()),
        };
        Self {
            stream: Some(Box::new(Stream::new(rng))),
        }
    }
}

impl fmt::Debug for ScalarRuinStreamState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ScalarRuinStreamState(..)")
    }
}

/// State stored by the future generic composed selector tree, never in a
/// selector through interior mutability.
pub(crate) enum ScalarNeighborhoodStreamState {
    Stateless,
    Ruin(ScalarRuinStreamState),
}

impl fmt::Debug for ScalarNeighborhoodStreamState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stateless => formatter.write_str("ScalarNeighborhoodStreamState::Stateless"),
            Self::Ruin(state) => formatter
                .debug_tuple("ScalarNeighborhoodStreamState::Ruin")
                .field(state)
                .finish(),
        }
    }
}

/// Cursor-owned candidate storage and one family state machine.
pub(crate) struct RuntimeScalarNeighborhoodCursor<'a, S>
where
    S: PlanningSolution,
    S::Score: Score,
{
    store: CandidateStore<S, RuntimeScalarMove<'a, S>>,
    state: RuntimeScalarCursorState<'a, S>,
}

enum RuntimeScalarCursorState<'a, S>
where
    S: PlanningSolution,
{
    Pending(
        &'a ScalarNeighborhoodLeaf<S>,
        MoveStreamContext,
        Option<swap::StaticSwapLegality>,
    ),
    Change(ChangeCursor<'a, S>),
    Swap(SwapCursor<'a, S>),
    NearbyChange(NearbyChangeCursor<'a, S>),
    NearbySwap(NearbySwapCursor<'a, S>),
    PillarChange(PillarChangeCursor<'a, S>),
    PillarSwap(PillarSwapCursor<'a, S>),
    RuinRecreate(RuinRecreateCursor<'a, S>),
}

impl<'a, S> RuntimeScalarCursorState<'a, S>
where
    S: PlanningSolution,
{
    fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        scan.check()?;
        // Prepare only a reached leaf. Publish a snapshot only once complete;
        // the ruin stream position and counted swap bounds stay fixed at open.
        if let Self::Pending(leaf, context, legality) = *self {
            // Only a fully implicit plan unifies draws and read patterns across
            // backends. Configured phases can also omit their selector.
            let automatic = context.adaptive_defaults && leaf.automatic_plan;
            *self = match leaf.spec {
                ScalarNeighborhoodSpec::Change {
                    value_candidate_limit,
                } => RuntimeScalarCursorState::Change(ChangeCursor::new(
                    &leaf.slot,
                    solution,
                    context,
                    value_candidate_limit,
                    automatic,
                    scan,
                )?),
                ScalarNeighborhoodSpec::Swap => RuntimeScalarCursorState::Swap(SwapCursor::new(
                    &leaf.slot, solution, context, legality, automatic, scan,
                )?),
                ScalarNeighborhoodSpec::NearbyChange {
                    max_nearby,
                    value_candidate_limit,
                } => RuntimeScalarCursorState::NearbyChange(NearbyChangeCursor::new(
                    &leaf.slot,
                    solution,
                    context,
                    max_nearby,
                    value_candidate_limit.unwrap_or(usize::MAX),
                )),
                ScalarNeighborhoodSpec::NearbySwap { max_nearby } => {
                    RuntimeScalarCursorState::NearbySwap(NearbySwapCursor::new(
                        &leaf.slot, solution, context, max_nearby,
                    ))
                }
                ScalarNeighborhoodSpec::PillarChange {
                    minimum_sub_pillar_size,
                    maximum_sub_pillar_size,
                    value_candidate_limit,
                } => RuntimeScalarCursorState::PillarChange(PillarChangeCursor::new(
                    &leaf.slot,
                    solution,
                    context,
                    minimum_sub_pillar_size,
                    maximum_sub_pillar_size,
                    value_candidate_limit,
                    scan,
                )?),
                ScalarNeighborhoodSpec::PillarSwap {
                    minimum_sub_pillar_size,
                    maximum_sub_pillar_size,
                } => RuntimeScalarCursorState::PillarSwap(PillarSwapCursor::new(
                    &leaf.slot,
                    solution,
                    context,
                    minimum_sub_pillar_size,
                    maximum_sub_pillar_size,
                    scan,
                )?),
                ScalarNeighborhoodSpec::RuinRecreate { .. } => unreachable!(),
            };
        }
        match self {
            Self::Pending(..) => unreachable!(),
            Self::Change(cursor) => cursor.next_recipe(solution, scan),
            Self::Swap(cursor) => cursor.next_recipe(solution, scan),
            Self::NearbyChange(cursor) => cursor.next_recipe(solution, scan),
            Self::NearbySwap(cursor) => cursor.next_recipe(solution, scan),
            Self::PillarChange(cursor) => cursor.next_recipe(solution, scan),
            Self::PillarSwap(cursor) => cursor.next_recipe(solution, scan),
            Self::RuinRecreate(cursor) => cursor.next_recipe(solution, scan),
        }
    }
}

impl<'a, S> RuntimeScalarNeighborhoodCursor<'a, S>
where
    S: PlanningSolution,
    S::Score: Score,
{
    pub(crate) fn reclaim_stream(&mut self, state: &mut ScalarNeighborhoodStreamState) {
        if let RuntimeScalarCursorState::RuinRecreate(cursor) = &mut self.state {
            let ScalarNeighborhoodStreamState::Ruin(stream) = state else {
                unreachable!("ruin cursor must return to its own stream");
            };
            cursor.reclaim(stream);
        }
    }

    pub(crate) fn pull_move(
        &mut self,
        solution: &S,
        work: &mut impl Observe,
    ) -> Option<RuntimeScalarMove<'a, S>> {
        if let RuntimeScalarCursorState::RuinRecreate(cursor) = &mut self.state {
            cursor.prepare(work)?;
        }
        self.state
            .next_recipe(solution, &mut Scan::new(work))
            .map(RuntimeScalarMove::from_recipe)
    }
}

impl<'a, S> MoveCursor<S, RuntimeScalarMove<'a, S>> for RuntimeScalarNeighborhoodCursor<'a, S>
where
    S: PlanningSolution,
    S::Score: Score,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        self.pull_move(solution, &mut ())
            .map(|mov| self.store.push(mov))
    }

    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, RuntimeScalarMove<'a, S>>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> RuntimeScalarMove<'a, S> {
        self.store.take_candidate(id)
    }

    fn next_owned_candidate(&mut self, solution: &S) -> Option<RuntimeScalarMove<'a, S>> {
        self.pull_move(solution, &mut ())
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}

pub(super) fn slot_identity<S>(slot: &RuntimeScalarSlot<S>) -> u64 {
    match slot {
        RuntimeScalarSlot::Static(slot) => {
            ((slot.descriptor_index as u64) << 32) ^ slot.variable_index as u64
        }
        RuntimeScalarSlot::Dynamic(slot) => ((slot.entity.0 as u64) << 32) ^ slot.variable.0 as u64,
    }
}
