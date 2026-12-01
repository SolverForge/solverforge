use super::*;
use crate::stream::relational::operator::FilterPredicate;

/// The authored penta filter as the top join's row filter: it runs when the
/// join finds a row, so a rejected row is never retained, and evaluate,
/// match_count, initialize, and mutations all honor it exactly once.
pub struct PentaRowFilter<F, A, B, C, D, E> {
    filter: F,
    marker: PhantomData<fn() -> (A, B, C, D, E)>,
}

impl<F, A, B, C, D, E> PentaRowFilter<F, A, B, C, D, E> {
    pub(super) fn new(filter: F) -> Self {
        Self {
            filter,
            marker: PhantomData,
        }
    }
}

impl<'x, S, A, B, C, D, E, F>
    FilterPredicate<
        S,
        Pair<Pair<Pair<Pair<Leaf<'x, A>, Leaf<'x, B>>, Leaf<'x, C>>, Leaf<'x, D>>, Leaf<'x, E>>,
    > for PentaRowFilter<F, A, B, C, D, E>
where
    F: PentaFilter<S, A, B, C, D, E>,
{
    #[inline(always)]
    fn accepts(
        &self,
        solution: &S,
        row: &Pair<
            Pair<Pair<Pair<Leaf<'x, A>, Leaf<'x, B>>, Leaf<'x, C>>, Leaf<'x, D>>,
            Leaf<'x, E>,
        >,
    ) -> bool {
        F::ACCEPTS_ALL
            || self.filter.test(
                solution,
                row.left.left.left.left.entity,
                row.left.left.left.right.entity,
                row.left.left.right.entity,
                row.left.right.entity,
                row.right.entity,
                row.left.left.left.left.index,
                row.left.left.left.right.index,
                row.left.left.right.index,
                row.left.right.index,
                row.right.index,
            )
    }
}

/// The scored penta tree: its top join retains only the rows the authored
/// filter accepts.
pub(crate) type PentaScored<S, A, B, C, D, E, EA, EB, EC, ED, EE, P1, P2, P3, P4, F> = JoinNode<
    S,
    JoinNode<
        S,
        JoinNode<
            S,
            JoinNode<
                S,
                CollectionNode<S, EA>,
                CollectionNode<S, EB>,
                <P1 as CompileCondition>::Plan,
            >,
            CollectionNode<S, EC>,
            <P2 as CompileCondition>::Plan,
        >,
        CollectionNode<S, ED>,
        <P3 as CompileCondition>::Plan,
    >,
    CollectionNode<S, EE>,
    <P4 as CompileCondition>::Plan,
    PentaRowFilter<F, A, B, C, D, E>,
>;
