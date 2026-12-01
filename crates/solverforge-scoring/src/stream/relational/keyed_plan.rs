//! Keyed regain probes for retained complements.
//!
//! `JoinNode` probes by rows. A complement's restore pass needs the probe by
//! KEY: when a result row is removed, the targets that may regain their
//! default are the live left rows still indexed under the removed row's key.
//! Capturing row handles at index time instead would replay stale handles after
//! a target retracts and re-inserts (new generation on the same slot), skipping
//! their defaults — traced as a retained-vs-full-evaluation divergence. The key
//! is stable where handles are not, so the node reads the removed row's key
//! back from its index and re-derives current target handles from the left
//! index.

use crate::stream::joiner::plan::{EqualityPlan, IndexedPlan};
use crate::stream::relational::index::HashIndex;
use crate::stream::relational::RowHandle;

pub trait KeyedRegain: IndexedPlan {
    /// Appends the live left rows indexed under the key of one live right
    /// row. May include rows of a colliding key: the regain pass re-checks
    /// every row it is given.
    fn extend_left_rows_sharing_key(
        &self,
        indexes: &Self::Indexes,
        right: RowHandle,
        out: &mut Vec<RowHandle>,
    );
}

/// Hash-indexed equality plans: both indexes are keyed by the plan's own
/// `EqualityPlan::Key`, so the probe reads the right row's retained key and
/// looks it up on the left.
impl<P> KeyedRegain for P
where
    P: EqualityPlan
        + IndexedPlan<
            Indexes = (
                HashIndex<<P as EqualityPlan>::Key>,
                HashIndex<<P as EqualityPlan>::Key>,
            ),
        >,
{
    #[inline]
    fn extend_left_rows_sharing_key(
        &self,
        indexes: &Self::Indexes,
        right: RowHandle,
        out: &mut Vec<RowHandle>,
    ) {
        if let Some(key) = indexes.1.key_of(right) {
            out.extend_from_slice(indexes.0.lookup(key));
        }
    }
}
