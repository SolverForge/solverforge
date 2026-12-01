//! Equality between a grouped row's own key and a key read off the other side.
//!
//! A group owns its key, so the group side is indexed by the key's hash only
//! (`HashedIndex`) and never copies it; the other side computes its key by
//! value and is indexed exactly (`HashIndex`). A probe into the hashed side may
//! return groups of a colliding key, so that probe direction compares keys;
//! the other direction is exact.

use std::borrow::Cow;
use std::hash::Hash;
use std::marker::PhantomData;

use super::ViewKey;
use crate::stream::joiner::plan::{CompileCondition, EqualityKind, ExecutablePlan, IndexedPlan};
use crate::stream::joiner::Joiner;
use crate::stream::relational::index::{HashIndex, HashedIndex};
use crate::stream::relational::keyed_plan::KeyedRegain;
use crate::stream::relational::operator::{GroupView, Operator};
use crate::stream::relational::{hash_key, RowHandle};

/// The grouped rows are the join's left input.
pub struct GroupLeft;

/// The grouped rows are the join's right input.
pub struct GroupRight;

/// Matches a grouped row's key to `key` of the other input's rows. `Side`
/// says which input is grouped.
pub struct GroupEqualPlan<K, KeyFn, Side> {
    key: KeyFn,
    marker: PhantomData<fn() -> (K, Side)>,
}

impl<K, KeyFn, Side> GroupEqualPlan<K, KeyFn, Side> {
    /// Creates the plan reading the other input's key with `key`.
    pub fn new(key: KeyFn) -> Self {
        Self {
            key,
            marker: PhantomData,
        }
    }
}

impl<K, KeyFn, Side> CompileCondition for GroupEqualPlan<K, KeyFn, Side> {
    type Plan = Self;
    fn compile(self) -> Self {
        self
    }
}

impl<K: Eq + Hash, KeyFn> IndexedPlan for GroupEqualPlan<K, KeyFn, GroupRight> {
    type Kind = EqualityKind;
    type Indexes = (HashIndex<K>, HashedIndex);
    fn new_indexes(&self) -> Self::Indexes {
        (HashIndex::new(), HashedIndex::new())
    }
    fn remove_left(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.0.remove(h);
    }
    fn remove_right(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.1.remove(h);
    }
}

impl<K: Eq + Hash, KeyFn> IndexedPlan for GroupEqualPlan<K, KeyFn, GroupLeft> {
    type Kind = EqualityKind;
    type Indexes = (HashedIndex, HashIndex<K>);
    fn new_indexes(&self) -> Self::Indexes {
        (HashedIndex::new(), HashIndex::new())
    }
    fn remove_left(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.0.remove(h);
    }
    fn remove_right(&self, i: &mut Self::Indexes, h: RowHandle) {
        i.1.remove(h);
    }
}

impl<L, S, O, K, A, V, R, KeyFn> Joiner<L, GroupView<'_, S, O, K, A, V, R>>
    for GroupEqualPlan<K, KeyFn, GroupRight>
where
    S: 'static,
    O: Operator<S>,
    K: PartialEq,
    KeyFn: ViewKey<L, Key = K> + Send + Sync,
{
    #[inline]
    fn matches(&self, left: &L, right: &GroupView<'_, S, O, K, A, V, R>) -> bool {
        self.key.key(left) == *right.key
    }
}

impl<S, O, K, A, V, R, RV, KeyFn> Joiner<GroupView<'_, S, O, K, A, V, R>, RV>
    for GroupEqualPlan<K, KeyFn, GroupLeft>
where
    S: 'static,
    O: Operator<S>,
    K: PartialEq,
    KeyFn: ViewKey<RV, Key = K> + Send + Sync,
{
    #[inline]
    fn matches(&self, left: &GroupView<'_, S, O, K, A, V, R>, right: &RV) -> bool {
        *left.key == self.key.key(right)
    }
}

impl<L, S, O, K, A, V, R, KeyFn> ExecutablePlan<L, GroupView<'_, S, O, K, A, V, R>>
    for GroupEqualPlan<K, KeyFn, GroupRight>
where
    S: 'static,
    O: Operator<S>,
    K: Eq + Hash,
    KeyFn: ViewKey<L, Key = K> + Send + Sync,
{
    #[inline]
    fn right_candidate_matches(&self, left: &L, right: &GroupView<'_, S, O, K, A, V, R>) -> bool {
        self.matches(left, right)
    }
    #[inline]
    fn left_candidate_matches(&self, _: &L, _: &GroupView<'_, S, O, K, A, V, R>) -> bool {
        true
    }
    fn insert_left(&self, i: &mut Self::Indexes, h: RowHandle, row: &L) {
        i.0.insert(h, self.key.key(row));
    }
    fn insert_right(
        &self,
        i: &mut Self::Indexes,
        h: RowHandle,
        row: &GroupView<'_, S, O, K, A, V, R>,
    ) {
        i.1.insert(h, hash_key(row.key));
    }
    fn insert_right_transient(
        &self,
        i: &mut Self::Indexes,
        h: RowHandle,
        row: &GroupView<'_, S, O, K, A, V, R>,
    ) {
        i.1.insert_transient(h, hash_key(row.key));
    }
    fn right_candidates<'i>(&self, i: &'i Self::Indexes, row: &L) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.1.lookup(&self.key.key(row)))
    }
    fn left_candidates<'i>(
        &self,
        i: &'i Self::Indexes,
        row: &GroupView<'_, S, O, K, A, V, R>,
    ) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.0.lookup(row.key))
    }
}

impl<S, O, K, A, V, R, RV, KeyFn> ExecutablePlan<GroupView<'_, S, O, K, A, V, R>, RV>
    for GroupEqualPlan<K, KeyFn, GroupLeft>
where
    S: 'static,
    O: Operator<S>,
    K: Eq + Hash,
    KeyFn: ViewKey<RV, Key = K> + Send + Sync,
{
    #[inline]
    fn right_candidate_matches(&self, _: &GroupView<'_, S, O, K, A, V, R>, _: &RV) -> bool {
        true
    }
    #[inline]
    fn left_candidate_matches(&self, left: &GroupView<'_, S, O, K, A, V, R>, right: &RV) -> bool {
        self.matches(left, right)
    }
    fn insert_left(
        &self,
        i: &mut Self::Indexes,
        h: RowHandle,
        row: &GroupView<'_, S, O, K, A, V, R>,
    ) {
        i.0.insert(h, hash_key(row.key));
    }
    fn insert_right(&self, i: &mut Self::Indexes, h: RowHandle, row: &RV) {
        i.1.insert(h, self.key.key(row));
    }
    fn insert_right_transient(&self, i: &mut Self::Indexes, h: RowHandle, row: &RV) {
        i.1.insert_transient(h, self.key.key(row));
    }
    fn right_candidates<'i>(
        &self,
        i: &'i Self::Indexes,
        row: &GroupView<'_, S, O, K, A, V, R>,
    ) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.1.lookup(row.key))
    }
    fn left_candidates<'i>(&self, i: &'i Self::Indexes, row: &RV) -> Cow<'i, [RowHandle]> {
        Cow::Borrowed(i.0.lookup(&self.key.key(row)))
    }
}

impl<K: Eq + Hash, KeyFn> KeyedRegain for GroupEqualPlan<K, KeyFn, GroupRight> {
    /// Targets whose key hashes like the group's: a superset of the targets
    /// sharing its key, which the regain pass tolerates.
    fn extend_left_rows_sharing_key(
        &self,
        i: &Self::Indexes,
        right: RowHandle,
        out: &mut Vec<RowHandle>,
    ) {
        if let Some(hash) = i.1.hash_of(right) {
            i.0.extend_hash(hash, out);
        }
    }
}
