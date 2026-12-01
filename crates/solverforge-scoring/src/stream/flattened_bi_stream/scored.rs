//! Row filter of the flattened bi-constraint.
//!
//! The join tree publishes `Pair<Leaf<A>, FlattenView<Leaf<B>, C>>`: the left
//! entity plus the flattened child with its owning B row. The authored bi filter
//! runs on `(A, C)` with the A and owning-B source indexes as the join's row
//! filter, so a rejected row is never retained and evaluate, match_count,
//! initialize, and mutations honor it exactly once.

use std::marker::PhantomData;

use super::super::filter::BiFilter;
use super::super::relational::operator::{FilterPredicate, FlattenView, Pair};
use super::super::relational::Leaf;

/// The authored flattened-bi filter as the join's row filter.
pub struct FlattenedBiRowFilter<F, A, B, C> {
    filter: F,
    marker: PhantomData<fn() -> (A, B, C)>,
}

impl<F, A, B, C> FlattenedBiRowFilter<F, A, B, C> {
    pub(super) fn new(filter: F) -> Self {
        Self {
            filter,
            marker: PhantomData,
        }
    }
}

impl<'x, S, A, B, C, F> FilterPredicate<S, Pair<Leaf<'x, A>, FlattenView<'x, Leaf<'x, B>, C>>>
    for FlattenedBiRowFilter<F, A, B, C>
where
    F: BiFilter<S, A, C>,
{
    const ACCEPTS_ALL: bool = F::ACCEPTS_ALL;

    #[inline(always)]
    fn accepts(
        &self,
        solution: &S,
        row: &Pair<Leaf<'x, A>, FlattenView<'x, Leaf<'x, B>, C>>,
    ) -> bool {
        self.filter.test(
            solution,
            row.left.entity,
            row.right.value,
            row.left.index,
            row.right.input.index,
        )
    }
}
