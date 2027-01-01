mod change;
mod draws;
mod pillar;
mod ruin;
mod scan;
mod swap;
use crate::stats::choice::Observe;
use scan::Scan;

use std::fmt;

use rand::rngs::SmallRng;
use rand::SeedableRng;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::builder::context::{
    scalar_access::{CompiledScalarSlot, ScalarSlotRef},
    ProviderStorage,
};
#[cfg(test)]
use crate::builder::RuntimeScalarSlot;
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};
#[cfg(test)]
use crate::heuristic::selector::move_selector::{CandidateStore, MoveCandidateRef, MoveCursor};
use crate::heuristic::selector::pillar_support::PillarGroups;
use crate::heuristic::selector::seed::scoped_seed;
use crate::heuristic::selector::snapshots::SnapshotWriter;

use super::r#move::RuntimeScalarMove;
#[cfg(test)]
use super::spec::ScalarNeighborhoodBindingError;
use super::spec::{RuntimeScalarRecipe, ScalarNeighborhoodSpec};

use change::{ChangeCursor, NearbyChangeCursor};
use pillar::{PillarChangeCursor, PillarSwapCursor};
use ruin::{RuinRecreateCursor, Stream};
use swap::{NearbySwapCursor, SwapCursor};

/// One frozen scalar leaf. The generic composed tree owns composition and
/// per-solve state; this type only opens one family cursor for one slot.
#[derive(Debug)]
pub(crate) struct ScalarNeighborhoodLeaf<T> {
    spec: ScalarNeighborhoodSpec,
    slot: T,
    random_seed: Option<u64>,
    automatic_plan: bool,
}

pub(crate) struct BoundScalarLeaf<'a, S> {
    spec: &'a ScalarNeighborhoodSpec,
    slot: ScalarSlotRef<'a, S>,
    random_seed: Option<u64>,
    automatic_plan: bool,
}

impl<T> ScalarNeighborhoodLeaf<T> {
    fn with_slot<'a, S>(&'a self, slot: ScalarSlotRef<'a, S>) -> BoundScalarLeaf<'a, S> {
        BoundScalarLeaf {
            spec: &self.spec,
            slot,
            random_seed: self.random_seed,
            automatic_plan: self.automatic_plan,
        }
    }
}

impl ScalarNeighborhoodLeaf<CompiledScalarSlot> {
    pub(crate) fn with_automatic_plan(mut self, automatic: bool) -> Self {
        self.automatic_plan = automatic;
        self
    }
    pub(crate) fn bind<'a, S, V, DM, IDM>(
        &'a self,
        providers: &'a ProviderStorage<S, V, DM, IDM>,
    ) -> BoundScalarLeaf<'a, S> {
        self.with_slot(self.slot.bind(providers))
    }
    pub(crate) fn new(
        spec: ScalarNeighborhoodSpec,
        slot: CompiledScalarSlot,
        random_seed: Option<u64>,
    ) -> Self {
        Self {
            spec,
            slot,
            random_seed,
            automatic_plan: false,
        }
    }
}

#[cfg(test)]
impl<S: PlanningSolution> ScalarNeighborhoodLeaf<RuntimeScalarSlot<S>> {
    pub(crate) fn from_spec(
        spec: ScalarNeighborhoodSpec,
        slot: RuntimeScalarSlot<S>,
        random_seed: Option<u64>,
    ) -> Result<Self, ScalarNeighborhoodBindingError> {
        ScalarNeighborhoodBindingError::validate_slot(spec.kind(), slot.as_ref())?;
        Ok(Self {
            spec,
            slot,
            random_seed,
            automatic_plan: false,
        })
    }
    pub(crate) fn view(&self) -> BoundScalarLeaf<'_, S> {
        self.with_slot(self.slot.as_ref())
    }
}

impl<'a, S: PlanningSolution> BoundScalarLeaf<'a, S> {
    pub(crate) fn new_stream_state(&self) -> ScalarNeighborhoodStreamState {
        match *self.spec {
            ScalarNeighborhoodSpec::RuinRecreate { .. } => ScalarNeighborhoodStreamState::Ruin(
                ScalarRuinStreamState::new(self.random_seed, self.slot),
            ),
            _ => ScalarNeighborhoodStreamState::Stateless,
        }
    }

    pub(crate) fn open_cursor_with_stream_state<D>(
        &self,
        state: &mut ScalarNeighborhoodStreamState,
        director: &D,
        context: MoveStreamContext,
    ) -> RuntimeScalarNeighborhoodCursor<'a, S>
    where
        D: Director<S>,
    {
        let solution = director.working_solution();
        let state = match *self.spec {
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
                self.spec,
                self.slot,
                self.automatic_plan,
                context,
                match (self.spec, self.slot) {
                    (ScalarNeighborhoodSpec::Swap, ScalarSlotRef::Static(slot)) => {
                        Some(swap::StaticSwapLegality::of(&slot.value_source, solution))
                    }
                    _ => None,
                },
            ),
        };
        RuntimeScalarNeighborhoodCursor {
            #[cfg(test)]
            store: CandidateStore::new(),
            retaining: None,
            state,
        }
    }

    pub(crate) fn open_cursor<D: Director<S>>(
        &self,
        director: &D,
    ) -> RuntimeScalarNeighborhoodCursor<'a, S> {
        self.open_cursor_with_context(director, MoveStreamContext::default())
    }

    pub(crate) fn open_cursor_with_context<D: Director<S>>(
        &self,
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
        match *self.spec {
            ScalarNeighborhoodSpec::RuinRecreate { moves_per_step, .. } => {
                usize::from(self.slot.entity_count(director.working_solution()) > 0)
                    .saturating_mul(moves_per_step)
            }
            _ => {
                let solution = director.working_solution();
                let mut cursor = self.open_cursor(director);
                let mut work = ();
                let mut scan = Scan::new(&mut work);
                cursor
                    .state
                    .prepare(solution, &mut scan)
                    .expect("unstoppable sizing");
                match &mut cursor.state {
                    RuntimeScalarCursorState::PillarChange(cursor) => {
                        std::iter::from_fn(|| cursor.next_value(solution, &mut scan)).count()
                    }
                    RuntimeScalarCursorState::PillarSwap(cursor) => {
                        std::iter::from_fn(|| cursor.next_pair(solution, &mut scan)).count()
                    }
                    state => {
                        std::iter::from_fn(|| state.next_basic_recipe(solution, &mut scan)).count()
                    }
                }
            }
        }
    }
}

/// Solve-owned random stream for exactly one ruin/recreate leaf.
pub(crate) struct ScalarRuinStreamState {
    stream: Option<Box<Stream>>,
}

impl ScalarRuinStreamState {
    fn new<S>(random_seed: Option<u64>, slot: ScalarSlotRef<'_, S>) -> Self {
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

/// One family state machine feeding the composed candidate store.
pub(crate) struct RuntimeScalarNeighborhoodCursor<'a, S: PlanningSolution> {
    // Only standalone selector tests retain moves here. The compiled leaf
    // transfers each move directly into its outer candidate store.
    #[cfg(test)]
    store: CandidateStore<S, RuntimeScalarMove<'a, S>>,
    pub(crate) retaining: Option<usize>,
    state: RuntimeScalarCursorState<'a, S>,
}

enum RuntimeScalarCursorState<'a, S>
where
    S: PlanningSolution,
{
    Pending(
        &'a ScalarNeighborhoodSpec,
        ScalarSlotRef<'a, S>,
        bool,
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
    fn prepare(&mut self, solution: &S, scan: &mut Scan<impl Observe>) -> Option<()> {
        scan.check()?;
        // Prepare only a reached leaf. Publish a snapshot only once complete;
        // the ruin stream position and counted swap bounds stay fixed at open.
        if let Self::Pending(spec, slot, automatic_plan, context, legality) = *self {
            // Only a fully implicit plan unifies draws and read patterns across
            // backends. Configured phases can also omit their selector.
            let automatic = context.adaptive_defaults && automatic_plan;
            *self = match *spec {
                ScalarNeighborhoodSpec::Change {
                    value_candidate_limit,
                } => RuntimeScalarCursorState::Change(ChangeCursor::new(
                    slot,
                    solution,
                    context,
                    value_candidate_limit,
                    automatic,
                    scan,
                )?),
                ScalarNeighborhoodSpec::Swap => RuntimeScalarCursorState::Swap(SwapCursor::new(
                    slot, solution, context, legality, automatic, scan,
                )?),
                ScalarNeighborhoodSpec::NearbyChange {
                    max_nearby,
                    value_candidate_limit,
                } => RuntimeScalarCursorState::NearbyChange(NearbyChangeCursor::new(
                    slot,
                    solution,
                    context,
                    max_nearby,
                    value_candidate_limit.unwrap_or(usize::MAX),
                )),
                ScalarNeighborhoodSpec::NearbySwap { max_nearby } => {
                    RuntimeScalarCursorState::NearbySwap(NearbySwapCursor::new(
                        slot, solution, context, max_nearby,
                    ))
                }
                ScalarNeighborhoodSpec::PillarChange {
                    minimum_sub_pillar_size,
                    maximum_sub_pillar_size,
                    value_candidate_limit,
                } => RuntimeScalarCursorState::PillarChange(PillarChangeCursor::new(
                    slot,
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
                    slot,
                    solution,
                    context,
                    minimum_sub_pillar_size,
                    maximum_sub_pillar_size,
                    scan,
                )?),
                ScalarNeighborhoodSpec::RuinRecreate { .. } => unreachable!(),
            };
        }
        Some(())
    }

    fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
        snapshots: &mut SnapshotWriter<'a, PillarGroups<usize>>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        self.prepare(solution, scan)?;
        match self {
            Self::PillarChange(cursor) => cursor.next_recipe(solution, scan, snapshots),
            Self::PillarSwap(cursor) => cursor.next_recipe(solution, scan, snapshots),
            state => state.next_basic_recipe(solution, scan),
        }
    }

    fn next_basic_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        match self {
            Self::Pending(..) => unreachable!(),
            Self::Change(cursor) => cursor.next_recipe(solution, scan),
            Self::Swap(cursor) => cursor.next_recipe(solution, scan),
            Self::NearbyChange(cursor) => cursor.next_recipe(solution, scan),
            Self::NearbySwap(cursor) => cursor.next_recipe(solution, scan),
            Self::PillarChange(_) | Self::PillarSwap(_) => unreachable!(),
            Self::RuinRecreate(_) => unreachable!("ruin draws use the sampled source store"),
        }
    }
}

impl<'a, S> RuntimeScalarNeighborhoodCursor<'a, S>
where
    S: PlanningSolution,
{
    pub(crate) fn reclaim_stream(&mut self, state: &mut ScalarNeighborhoodStreamState) {
        if let RuntimeScalarCursorState::RuinRecreate(cursor) = &mut self.state {
            let ScalarNeighborhoodStreamState::Ruin(stream) = state else {
                unreachable!("ruin cursor must return to its own stream");
            };
            cursor.reclaim(stream);
        }
    }

    pub(crate) fn pull_draw<W: Observe>(
        &mut self,
        solution: &S,
        work: &mut W,
        snapshots: &mut SnapshotWriter<'a, PillarGroups<usize>>,
    ) -> Option<(Option<CandidateId>, Option<RuntimeScalarMove<'a, S>>)> {
        if let RuntimeScalarCursorState::RuinRecreate(cursor) = &mut self.state {
            cursor.prepare(work)?;
            let (id, recipe) = cursor.next_recipe(solution, &mut Scan::new(work))?;
            return Some((id, recipe.map(RuntimeScalarMove::from_recipe)));
        }
        // Discovery wrappers around () share sizing's dispatch. A non-stopping
        // observer can still charge probes; keep it on the metered path.
        let recipe = if !W::CAN_STOP && work.meter().is_none() {
            self.state
                .next_recipe(solution, &mut Scan::new(&mut ()), snapshots)
        } else {
            self.state
                .next_recipe(solution, &mut Scan::new(work), snapshots)
        };
        Some((None, Some(RuntimeScalarMove::from_recipe(recipe?))))
    }

    #[cfg(test)]
    pub(crate) fn pull_move<W: Observe>(
        &mut self,
        solution: &S,
        work: &mut W,
    ) -> Option<RuntimeScalarMove<'a, S>> {
        let (draw, mov) = self.pull_draw(solution, work, &mut SnapshotWriter::empty())?;
        assert!(draw.is_none(), "random ruin requires draw IDs");
        mov
    }
}

#[cfg(test)]
impl<'a, S> MoveCursor<S, RuntimeScalarMove<'a, S>> for RuntimeScalarNeighborhoodCursor<'a, S>
where
    S: PlanningSolution,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        let (draw, mov) = self.pull_draw(solution, &mut (), &mut SnapshotWriter::empty())?;
        if let Some(mov) = mov {
            let stored = self.store.push(mov);
            if let Some(id) = draw {
                self.bind_draw(id, stored);
            }
            return Some(draw.unwrap_or(stored));
        }
        draw
    }

    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, RuntimeScalarMove<'a, S>>> {
        self.store.candidate(self.draw_source(id)?)
    }

    fn take_candidate(&mut self, id: CandidateId) -> RuntimeScalarMove<'a, S> {
        let (source, last) = self.release_draw(id).expect("live scalar draw");
        if !last {
            self.select_source(source);
        }
        self.store.take_candidate(source)
    }

    fn next_owned_candidate(&mut self, solution: &S) -> Option<RuntimeScalarMove<'a, S>> {
        self.pull_move(solution, &mut ())
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.release_draw(id)
            .is_some_and(|(source, last)| !last || self.store.release_candidate(source))
    }
}

pub(super) fn slot_identity<S>(slot: ScalarSlotRef<'_, S>) -> u64 {
    match slot {
        ScalarSlotRef::Static(slot) => {
            ((slot.descriptor_index as u64) << 32) ^ slot.variable_index as u64
        }
        ScalarSlotRef::Dynamic(slot) => ((slot.entity.0 as u64) << 32) ^ slot.variable.0 as u64,
    }
}
