//! Right-side key sources of the existence node.

use super::super::group_view::GroupView;
use super::super::Operator;
use crate::api::constraint_set::ListField;
use crate::stream::collection_extract::FlattenExtract;
use crate::stream::collector::Accumulator;
use crate::stream::relational::view_plan::ViewKey;
use crate::stream::relational::Leaf;

/// Membership key source for one right-side row.
///
/// Plain rows contribute their single equality key; a parent row contributes the
/// multiset of its children's keys, read straight from the solution. Either way
/// the contribution is pushed into the node's reused scratch buffer — right-side
/// children never become rows and never receive handles.
pub trait RightKeySet<V>: Send + Sync {
    /// The key type contributed.
    type Key;

    /// Pushes the keys `view` contributes onto `out`.
    fn push_keys(&self, view: &V, out: &mut Vec<Self::Key>);

    /// Whether the keys `view` contributes are read from the values of the
    /// planning list that `list` returns for the row's entity: `Some(true)`
    /// when they provably are, `None` when neither holds a value, and
    /// `Some(false)` otherwise. The default is `Some(false)`.
    fn keys_list_values<S>(&self, _view: &V, _solution: &S, _list: ListField<S>) -> Option<bool> {
        Some(false)
    }
}

/// One row, one key.
pub struct UnitKeys<VK>(VK);
impl<VK> UnitKeys<VK> {
    /// Wraps the view key extractor `inner`.
    pub fn new(inner: VK) -> Self {
        Self(inner)
    }
}
impl<V, VK, K> RightKeySet<V> for UnitKeys<VK>
where
    VK: ViewKey<V, Key = K> + Send + Sync,
{
    type Key = K;

    fn push_keys(&self, view: &V, out: &mut Vec<K>) {
        out.push(self.0.key(view));
    }
}

/// One parent row, its children's keys. The children are read through the
/// solution-borrowed flatten extractor, so a changed parent costs one pass over
/// its own elements and nothing is materialized.
pub struct ParentChildKeys<KB, F> {
    key_b: KB,
    flatten: F,
}
impl<KB, F> ParentChildKeys<KB, F> {
    /// Contributes `key_b(child)` for every child that `flatten` borrows from a
    /// parent row.
    pub fn new(key_b: KB, flatten: F) -> Self {
        Self { key_b, flatten }
    }
}
impl<P, B, KB, F, K> RightKeySet<Leaf<'_, P>> for ParentChildKeys<KB, F>
where
    KB: Fn(&B) -> K + Send + Sync,
    F: FlattenExtract<P, Item = B> + Send + Sync,
{
    type Key = K;

    fn push_keys(&self, view: &Leaf<'_, P>, out: &mut Vec<K>) {
        for child in self.flatten.extract(view.entity) {
            out.push((self.key_b)(child));
        }
    }

    /// The children are the list itself when both borrow the same non-empty
    /// buffer: no other field can share a list's heap allocation.
    fn keys_list_values<S>(
        &self,
        view: &Leaf<'_, P>,
        solution: &S,
        list: ListField<S>,
    ) -> Option<bool> {
        let children = self.flatten.extract(view.entity);
        let held = list(solution, view.index);
        if children.is_empty() && held.is_empty() {
            return None;
        }
        Some(
            std::mem::size_of::<B>() == std::mem::size_of::<usize>()
                && children.len() == held.len()
                && std::ptr::eq(children.as_ptr().cast::<()>(), held.as_ptr().cast::<()>()),
        )
    }
}

/// Pushes one key per grouped row: the group's aggregated result, read through
/// the accumulator so grouped-existence keys off the aggregate like any other view
/// key.
pub struct GroupRightKeys<RK>(RK);

impl<RK> GroupRightKeys<RK> {
    /// Wraps `inner`, which reads one key off a grouped row.
    pub fn new(inner: RK) -> Self {
        Self(inner)
    }
}

impl<'a, S: 'static, O: Operator<S>, K, A: Accumulator<V, R>, V, R, RK>
    RightKeySet<GroupView<'a, S, O, K, A, V, R>> for GroupRightKeys<RK>
where
    RK: Fn(&GroupView<'a, S, O, K, A, V, R>) -> K + Send + Sync,
    K: 'static,
{
    type Key = K;

    fn push_keys(&self, view: &GroupView<'a, S, O, K, A, V, R>, out: &mut Vec<K>) {
        out.push((self.0)(view));
    }
}
