use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::localsearch::vnd::VndSource;

use super::r#move::RuntimeNeighborhoodMove;
use super::{ProviderPhase, RuntimeNeighborhoodCursor, RuntimeNeighborhoodState};

impl<'phase, S, V, DM, IDM> VndSource<S, (), ProviderPhase<'phase, S, V, DM, IDM>>
    for RuntimeNeighborhoodState<S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S> + 'static,
{
    type Move<'step>
        = RuntimeNeighborhoodMove<'step, S, V, DM, IDM>
    where
        'phase: 'step;
    type Resources<'step>
        = ProviderPhase<'step, S, V, DM, IDM>
    where
        'phase: 'step;
    type Cursor<'step>
        = RuntimeNeighborhoodCursor<'step, S, V, DM, IDM>
    where
        'phase: 'step;

    fn open_step<'step, D: Director<S>>(
        &'step mut self,
        resources: &'step mut ProviderPhase<'phase, S, V, DM, IDM>,
        director: &D,
        context: MoveStreamContext,
    ) -> (Self::Cursor<'step>, Self::Resources<'step>) {
        let mut step = resources.reborrow();
        let cursor = self.open_cursor_with_resources(&mut step, director, context);
        (cursor, step)
    }
}
