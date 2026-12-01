use super::*;
use crate::stream::relational::operator::FilterPredicate;

/// The authored quad filter as the top join's row filter: it runs when the
/// join finds a row, so a rejected row is never retained, and evaluate,
/// match_count, initialize, and mutations all honor it exactly once.
pub struct QuadRowFilter<F, A, B, C, D> {
    filter: F,
    marker: PhantomData<fn() -> (A, B, C, D)>,
}

impl<F, A, B, C, D> QuadRowFilter<F, A, B, C, D> {
    pub(crate) fn new(filter: F) -> Self {
        Self {
            filter,
            marker: PhantomData,
        }
    }
}

impl<'x, S, A, B, C, D, F>
    FilterPredicate<S, Pair<Pair<Pair<Leaf<'x, A>, Leaf<'x, B>>, Leaf<'x, C>>, Leaf<'x, D>>>
    for QuadRowFilter<F, A, B, C, D>
where
    F: QuadFilter<S, A, B, C, D>,
{
    #[inline(always)]
    fn accepts(
        &self,
        solution: &S,
        row: &Pair<Pair<Pair<Leaf<'x, A>, Leaf<'x, B>>, Leaf<'x, C>>, Leaf<'x, D>>,
    ) -> bool {
        F::ACCEPTS_ALL
            || self.filter.test(
                solution,
                row.left.left.left.entity,
                row.left.left.right.entity,
                row.left.right.entity,
                row.right.entity,
                row.left.left.left.index,
                row.left.left.right.index,
                row.left.right.index,
                row.right.index,
            )
    }
}

/// The scored quad tree: its top join retains only the rows the authored
/// filter accepts.
pub(crate) type QuadScored<S, A, B, C, D, EA, EB, EC, ED, P1, P2, P3, F> = JoinNode<
    S,
    JoinNode<
        S,
        JoinNode<S, CollectionNode<S, EA>, CollectionNode<S, EB>, <P1 as CompileCondition>::Plan>,
        CollectionNode<S, EC>,
        <P2 as CompileCondition>::Plan,
    >,
    CollectionNode<S, ED>,
    <P3 as CompileCondition>::Plan,
    QuadRowFilter<F, A, B, C, D>,
>;
