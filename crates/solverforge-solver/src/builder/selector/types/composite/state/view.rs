//! A compiled product borrows its complete retained tree until cursor mutation.
use super::{PlanningSolution, Resolved, SequentialMoveCarrier};
use crate::heuristic::r#move::composite::ProductView;

pub(crate) enum CompositionView<'v, S: PlanningSolution, M: SequentialMoveCarrier<S>> {
    Borrowed(Resolved<'v, S, M>),
    Sequential(ProductView<'v, S, M>),
}

impl<S: PlanningSolution, M: SequentialMoveCarrier<S>> std::fmt::Debug
    for CompositionView<'_, S, M>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Borrowed(_) => "CompositionView::Borrowed(..)",
            Self::Sequential(_) => "CompositionView::Sequential(..)",
        })
    }
}
