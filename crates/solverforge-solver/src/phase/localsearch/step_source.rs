//! One step borrows an active neighborhood and its shared resources through commit.
use std::borrow::BorrowMut;
use std::marker::PhantomData;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::{CursorResources, MoveCursorSource};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{MoveStreamContext, ResourceMoveCursor};

/// The evaluator accepts any step lifetime, without requiring the source or
/// the solve-owned resource to live for that entire range of lifetimes.
pub(crate) trait StepMoves<S: PlanningSolution, Tag> {
    type Move<'step>: Move<S>;
}

pub(crate) trait StepSource<S: PlanningSolution, Tag, R>: StepMoves<S, Tag> {
    /// Dropped after commit or interruption, even on the final step.
    type Storage: Default;
    type Resources<'step>: CursorResources
    where
        Self: 'step,
        R: 'step;
    type View<'step>: BorrowMut<Self::Resources<'step>>
    where
        Self: 'step,
        R: 'step;
    type Cursor<'step>: ResourceMoveCursor<S, Self::Move<'step>, Self::Resources<'step>>
    where
        Self: 'step,
        R: 'step;

    fn adaptive(&mut self) -> bool;
    fn layout(&mut self) -> Vec<Vec<usize>>;
    fn open_step<'step, D: Director<S>>(
        &'step mut self,
        resources: &'step mut R,
        _: &'step mut Self::Storage,
        director: &D,
        context: MoveStreamContext,
    ) -> (Self::Cursor<'step>, Self::View<'step>);
}

/// The public selector contract fixes one move type across every step.
pub(crate) struct Fixed<M>(PhantomData<fn() -> M>);

impl<S: PlanningSolution, M: Move<S>, T: MoveCursorSource<S, M>> StepMoves<S, Fixed<M>> for T {
    type Move<'step> = M;
}

impl<S, M, T, R: CursorResources> StepSource<S, Fixed<M>, R> for T
where
    S: PlanningSolution,
    M: Move<S>,
    T: MoveCursorSource<S, M, Resources = R>,
{
    type Storage = ();
    type Resources<'step>
        = R
    where
        Self: 'step,
        R: 'step;
    type View<'step>
        = &'step mut R
    where
        Self: 'step,
        R: 'step;
    type Cursor<'step>
        = T::Cursor<'step>
    where
        Self: 'step,
        R: 'step;

    fn adaptive(&mut self) -> bool {
        self.adaptive_search()
    }
    fn layout(&mut self) -> Vec<Vec<usize>> {
        self.choice_layout()
    }
    fn open_step<'step, D: Director<S>>(
        &'step mut self,
        resources: &'step mut R,
        _: &'step mut Self::Storage,
        director: &D,
        context: MoveStreamContext,
    ) -> (Self::Cursor<'step>, Self::View<'step>) {
        (self.open_cursor(resources, director, context), resources)
    }
}
