use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::localsearch::{
    step_source::{StepMoves, StepSource},
    MoveCursorSource,
};

use super::r#move::RuntimeNeighborhoodMove;
use super::{ProviderPhase, RuntimeNeighborhoodCursor, RuntimeNeighborhoodState};

impl<S, V, DM, IDM> StepMoves<S, ()> for RuntimeNeighborhoodState<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    type Move<'step> = RuntimeNeighborhoodMove<'step, S, V, DM, IDM>;
}

impl<'phase, S, V, DM, IDM> StepSource<S, (), ProviderPhase<'phase, S, V, DM, IDM>>
    for RuntimeNeighborhoodState<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    type View<'step>
        = ProviderPhase<'step, S, V, DM, IDM>
    where
        'phase: 'step;
    type Storage = super::leaf::StepSnapshots;
    type Resources<'step>
        = ProviderPhase<'step, S, V, DM, IDM>
    where
        'phase: 'step;
    type Cursor<'step>
        = RuntimeNeighborhoodCursor<'step, S, V, DM, IDM>
    where
        'phase: 'step;

    fn adaptive(&mut self) -> bool {
        self.borrowed_source().adaptive_search()
    }
    fn layout(&mut self) -> Vec<Vec<usize>> {
        self.borrowed_source().choice_layout()
    }
    fn open_step<'step, D: Director<S>>(
        &'step mut self,
        resources: &'step mut ProviderPhase<'phase, S, V, DM, IDM>,
        storage: &'step mut Self::Storage,
        director: &D,
        context: MoveStreamContext,
    ) -> (Self::Cursor<'step>, Self::Resources<'step>) {
        let mut step = resources.reborrow(storage);
        let cursor = self.open_cursor_with_resources(&mut step, director, context);
        (cursor, step)
    }
}
