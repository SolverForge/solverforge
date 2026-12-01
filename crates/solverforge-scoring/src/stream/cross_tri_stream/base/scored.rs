use super::*;
use crate::stream::relational::operator::FilterPredicate;

/// The authored tri filter as the top join's row filter: it runs when the
/// join finds a row, so a rejected row is never retained, and evaluate,
/// match_count, initialize, and mutations all honor it exactly once.
pub struct TriRowFilter<F, A, B, C> {
    filter: F,
    marker: PhantomData<fn() -> (A, B, C)>,
}

impl<F, A, B, C> TriRowFilter<F, A, B, C> {
    pub(crate) fn new(filter: F) -> Self {
        Self {
            filter,
            marker: PhantomData,
        }
    }
}

impl<'x, S, A, B, C, F> FilterPredicate<S, Pair<Pair<Leaf<'x, A>, Leaf<'x, B>>, Leaf<'x, C>>>
    for TriRowFilter<F, A, B, C>
where
    F: TriFilter<S, A, B, C>,
{
    #[inline(always)]
    fn accepts(
        &self,
        solution: &S,
        row: &Pair<Pair<Leaf<'x, A>, Leaf<'x, B>>, Leaf<'x, C>>,
    ) -> bool {
        F::ACCEPTS_ALL
            || self.filter.test(
                solution,
                row.left.left.entity,
                row.left.right.entity,
                row.right.entity,
                row.left.left.index,
                row.left.right.index,
                row.right.index,
            )
    }
}

/// The scored tri tree: its top join retains only the rows the authored
/// filter accepts.
pub(crate) type TriScored<S, A, B, C, EA, EB, EC, P1, P2, F> = JoinNode<
    S,
    JoinNode<S, CollectionNode<S, EA>, CollectionNode<S, EB>, <P1 as CompileCondition>::Plan>,
    CollectionNode<S, EC>,
    <P2 as CompileCondition>::Plan,
    TriRowFilter<F, A, B, C>,
>;
