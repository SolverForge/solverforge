//! Re-keying one right row around a variable change by the difference of its
//! key contributions.

use std::hash::Hash;

use super::super::Operator;
use super::{ExistenceNode, RightKeySet};
use crate::stream::relational::view_plan::ViewKey;
use crate::stream::relational::RowHandle;

impl<S: 'static, L: Operator<S>, R: Operator<S>, K, LK, RK> ExistenceNode<S, L, R, K, LK, RK>
where
    K: Eq + Hash + 'static,
    for<'a> LK: ViewKey<L::View<'a>, Key = K>,
    for<'a> RK: RightKeySet<R::View<'a>, Key = K>,
{
    /// Parks the contribution of the single right row a retraction of
    /// `(descriptor, index)` removed, so the entity's insert can apply only
    /// the keys its change moved. Returns whether the row was parked.
    pub(super) fn park_right(
        &mut self,
        descriptor: usize,
        index: usize,
        handle: RowHandle,
    ) -> bool {
        if self
            .parked
            .iter()
            .any(|&(d, i, _)| (d, i) == (descriptor, index))
        {
            return false;
        }
        let Some(slot) = self.right_stored.remove(handle) else {
            return false;
        };
        self.parked.push((descriptor, index, slot));
        true
    }

    /// Settles the contribution parked for `(descriptor, index)` against the
    /// rows its insert produced. One re-inserted row keeps the keys its old
    /// and new contributions share at both ends and moves only the keys in
    /// between, so an edit inside a long list touches the keys it changed
    /// rather than every key of the list. Any other shape takes the whole
    /// parked contribution and leaves `right_inserted` to the full insert.
    pub(super) fn settle_parked(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        right_inserted: &mut Vec<RowHandle>,
    ) {
        let Some(position) = self
            .parked
            .iter()
            .position(|&(d, i, _)| (d, i) == (descriptor, index))
        else {
            return;
        };
        let (_, _, mut old) = self.parked.swap_remove(position);
        let row = match right_inserted.as_slice() {
            [handle] => self
                .right
                .resolve(solution, *handle)
                .map(|row| (*handle, row)),
            _ => None,
        };
        let Some((handle, row)) = row else {
            for &k in &old {
                self.keys.take(k, 1);
            }
            old.clear();
            self.retired.push(old);
            return;
        };
        let mut new = self.retired.pop().unwrap_or_default();
        new.clear();
        self.key_scratch.clear();
        self.right_keys.push_keys(&row, &mut self.key_scratch);
        for k in self.key_scratch.drain(..) {
            new.push(self.keys.intern(k));
        }
        let prefix = old
            .iter()
            .zip(new.iter())
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        for &k in &old[prefix..old.len() - suffix] {
            self.keys.take(k, 1);
        }
        for &k in &new[prefix..new.len() - suffix] {
            self.keys.add(k, 1);
        }
        old.clear();
        self.retired.push(old);
        self.right_stored.insert(handle, new);
        right_inserted.clear();
    }
}
