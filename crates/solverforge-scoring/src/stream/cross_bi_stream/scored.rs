//! Generic terminal path for the fluent cross-bi stream.
//!
//! A `Bi` finalizes onto the same `OperatorTerminal` used by the canonical
//! tri chain: the first relationship is the stream's own unary key pair,
//! adapted onto borrowed `Leaf` views by `BiUnaryPlan`, and the authored
//! `BiFilter` runs inside the scored operator so evaluate, match_count,
//! initialize, and mutations honor it exactly once. No shared-key retention
//! engine is involved.

use std::borrow::Cow;
use std::hash::Hash;
use std::marker::PhantomData;

use super::super::filter::BiFilter;
use super::super::joiner::plan::{CompileCondition, EqualityKind, ExecutablePlan, IndexedPlan};
use super::super::joiner::Joiner;
use super::super::relational::index::HashIndex;
use super::super::relational::operator::{FilterPredicate, Pair};
use super::super::relational::{Leaf, RowHandle};

/// The predicate first-join plan: an explicit opposite-input scan.
///
/// Non-indexable by construction, so it never fabricates a constant equality
/// key. It executes the raw entity predicate on the borrowed `Leaf` views the
/// join operator probes with, and names the plan type so the fluent stream can
/// avoid `impl Trait` in associated-type position.
pub struct BiPredicatePlan<P> {
    predicate: P,
}

impl<P> BiPredicatePlan<P> {
    #[doc(hidden)]
    pub fn new(predicate: P) -> Self {
        Self { predicate }
    }
}

impl<P> CompileCondition for BiPredicatePlan<P> {
    type Plan = Self;
    fn compile(self) -> Self {
        self
    }
}

impl<P> IndexedPlan for BiPredicatePlan<P> {
    type Kind = super::super::joiner::plan::ResidualKind;
    /// The scan side keeps its handles in one contiguous list so candidate
    /// probing borrows them directly instead of rebuilding a Vec per left row.
    type Indexes = (Vec<RowHandle>, Vec<RowHandle>);
    fn new_indexes(&self) -> Self::Indexes {
        (Vec::new(), Vec::new())
    }
    fn remove_left(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.0.retain(|x| *x != h);
    }
    fn remove_right(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.1.retain(|x| *x != h);
    }
}

impl<'x, A, B, P> Joiner<Leaf<'x, A>, Leaf<'x, B>> for BiPredicatePlan<P>
where
    P: Fn(&A, &B) -> bool + Send + Sync,
{
    fn matches(&self, left: &Leaf<'x, A>, right: &Leaf<'x, B>) -> bool {
        (self.predicate)(left.entity, right.entity)
    }
}

impl<'x, A, B, P> ExecutablePlan<Leaf<'x, A>, Leaf<'x, B>> for BiPredicatePlan<P>
where
    P: Fn(&A, &B) -> bool + Send + Sync,
{
    fn insert_left(&self, i: &mut Self::Indexes, h: RowHandle, _: &Leaf<'x, A>) {
        i.0.push(h);
    }
    fn insert_right(&self, i: &mut Self::Indexes, h: RowHandle, _: &Leaf<'x, B>) {
        i.1.push(h);
    }
    fn right_candidates<'i>(&self, i: &'i Self::Indexes, _: &Leaf<'x, A>) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.1.as_slice())
    }
    fn left_candidates<'i>(&self, i: &'i Self::Indexes, _: &Leaf<'x, B>) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.0.as_slice())
    }
}

/// The first-join plan as compiled from a Bi stream's unary key pair.
///
/// Keys take entities, not rows; the adapter lifts them onto the borrowed
/// `Leaf` views the join operator probes with. Both closure types stay
/// concrete and monomorphized.
pub struct BiUnaryPlan<K, KA, KB> {
    key_a: KA,
    key_b: KB,
    marker: PhantomData<fn() -> K>,
}

impl<K, KA, KB> BiUnaryPlan<K, KA, KB> {
    #[doc(hidden)]
    pub fn new(key_a: KA, key_b: KB) -> Self {
        Self {
            key_a,
            key_b,
            marker: PhantomData,
        }
    }

    /// Borrows the unary key pair for stream methods that need the raw keys
    /// (grouping, projection, flattening). The join/finalize paths use the plan
    /// itself, never these accessors.
    #[doc(hidden)]
    pub fn into_keys(self) -> (KA, KB) {
        (self.key_a, self.key_b)
    }
}

impl<K, KA, KB> CompileCondition for BiUnaryPlan<K, KA, KB> {
    type Plan = Self;
    fn compile(self) -> Self {
        self
    }
}

impl<K: Eq + Hash + Clone, KA, KB> IndexedPlan for BiUnaryPlan<K, KA, KB> {
    type Kind = EqualityKind;
    type Indexes = (HashIndex<K>, HashIndex<K>);
    fn new_indexes(&self) -> Self::Indexes {
        (HashIndex::new(), HashIndex::new())
    }
    fn remove_left(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.0.remove(h);
    }
    fn remove_right(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.1.remove(h);
    }
}

impl<'x, A, B, K, KA, KB> Joiner<Leaf<'x, A>, Leaf<'x, B>> for BiUnaryPlan<K, KA, KB>
where
    K: PartialEq,
    KA: Fn(&A) -> K + Send + Sync,
    KB: Fn(&B) -> K + Send + Sync,
{
    fn matches(&self, left: &Leaf<'x, A>, right: &Leaf<'x, B>) -> bool {
        (self.key_a)(left.entity) == (self.key_b)(right.entity)
    }
}

impl<'x, A, B, K, KA, KB> ExecutablePlan<Leaf<'x, A>, Leaf<'x, B>> for BiUnaryPlan<K, KA, KB>
where
    K: Eq + Hash + Clone,
    KA: Fn(&A) -> K + Send + Sync,
    KB: Fn(&B) -> K + Send + Sync,
{
    fn candidate_matches(&self, left: &Leaf<'x, A>, right: &Leaf<'x, B>) -> bool {
        self.matches(left, right)
    }
    fn insert_left(&self, i: &mut Self::Indexes, h: RowHandle, row: &Leaf<'x, A>) {
        i.0.insert(h, (self.key_a)(row.entity));
    }
    fn insert_right(&self, i: &mut Self::Indexes, h: RowHandle, row: &Leaf<'x, B>) {
        i.1.insert(h, (self.key_b)(row.entity));
    }
    fn insert_right_transient(&self, i: &mut Self::Indexes, h: RowHandle, row: &Leaf<'x, B>) {
        i.1.insert_transient(h, (self.key_b)(row.entity));
    }
    fn right_candidates<'i>(
        &self,
        i: &'i Self::Indexes,
        row: &Leaf<'x, A>,
    ) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.1.lookup(&(self.key_a)(row.entity)))
    }
    fn left_candidates<'i>(&self, i: &'i Self::Indexes, row: &Leaf<'x, B>) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.0.lookup(&(self.key_b)(row.entity)))
    }
}

/// The authored bi filter as a join's row filter: it runs when the join finds
/// a pair, so a rejected pair is never retained, and evaluate, match_count,
/// initialize, and mutations all honor it exactly once.
pub struct BiRowFilter<F, A, B> {
    filter: F,
    marker: PhantomData<fn() -> (A, B)>,
}

impl<F, A, B> BiRowFilter<F, A, B> {
    pub(super) fn new(filter: F) -> Self {
        Self {
            filter,
            marker: PhantomData,
        }
    }
}

impl<'x, S, A, B, F> FilterPredicate<S, Pair<Leaf<'x, A>, Leaf<'x, B>>> for BiRowFilter<F, A, B>
where
    F: BiFilter<S, A, B>,
{
    #[inline(always)]
    fn accepts(&self, solution: &S, row: &Pair<Leaf<'x, A>, Leaf<'x, B>>) -> bool {
        F::ACCEPTS_ALL
            || self.filter.test(
                solution,
                row.left.entity,
                row.right.entity,
                row.left.index,
                row.right.index,
            )
    }
}
