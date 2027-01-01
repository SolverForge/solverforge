use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{
    MoveSelector, MoveStreamContext, ResourceMoveCursor,
};
use crate::phase::localsearch::{CursorResources, MoveCursorSource, SelectorCursorSource};

/// One VND step borrows only the active neighborhood and the shared phase resources.
/// Stock selectors use their fixed move type as the tag; compiled moves borrow both owners.
pub(crate) trait VndSource<S: PlanningSolution, Tag, R> {
    type Move<'step>: Move<S>
    where
        Self: 'step,
        R: 'step;
    type Resources<'step>: CursorResources
    where
        Self: 'step,
        R: 'step;
    type Cursor<'step>: ResourceMoveCursor<S, Self::Move<'step>, Self::Resources<'step>>
    where
        Self: 'step,
        R: 'step;

    fn open_step<'step, D: Director<S>>(
        &'step mut self,
        resources: &'step mut R,
        director: &D,
        context: MoveStreamContext,
    ) -> (Self::Cursor<'step>, Self::Resources<'step>);
}

impl<S, M, MS> VndSource<S, M, ()> for SelectorCursorSource<MS>
where
    S: PlanningSolution,
    M: Move<S>,
    MS: MoveSelector<S, M>,
{
    type Move<'step>
        = M
    where
        Self: 'step;
    type Resources<'step>
        = ()
    where
        Self: 'step;
    type Cursor<'step>
        = <Self as MoveCursorSource<S, M>>::Cursor<'step>
    where
        Self: 'step;

    fn open_step<'step, D: Director<S>>(
        &'step mut self,
        resources: &'step mut (),
        director: &D,
        context: MoveStreamContext,
    ) -> (Self::Cursor<'step>, Self::Resources<'step>) {
        (self.open_cursor(resources, director, context), ())
    }
}
