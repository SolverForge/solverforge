//! How an existence node couples list edits to different entities.

use std::hash::Hash;

use super::super::Operator;
use super::{ExistenceNode, RightKeySet};
use crate::api::constraint_set::{EditCoupling, ListField};
use crate::stream::relational::view_plan::ViewKey;

impl<S: 'static, L: Operator<S>, R: Operator<S>, K, LK, RK> ExistenceNode<S, L, R, K, LK, RK>
where
    K: Eq + Hash + 'static,
    for<'a> LK: ViewKey<L::View<'a>, Key = K>,
    for<'a> RK: RightKeySet<R::View<'a>, Key = K>,
{
    /// [`EditCoupling::HeldValues`] when list edits of `descriptor` leave the
    /// left rows alone and the right side contributes exactly the keys of the
    /// values the class's planning lists hold, read from the lists
    /// themselves: an insertion then moves the one key count its value sets,
    /// whichever entity holds the value. [`EditCoupling::Coupled`] otherwise,
    /// and while no list holds a value to prove where the keys come from.
    pub(super) fn held_values_coupling(
        &self,
        solution: &S,
        descriptor: usize,
        list: ListField<S>,
    ) -> EditCoupling {
        if self.left.edit_coupling(solution, descriptor, list) != EditCoupling::Unaffected
            || !self.right.rows_every_entity_of(descriptor)
        {
            return EditCoupling::Coupled;
        }
        let mut proven = false;
        let mut disproven = false;
        let right_keys = &self.right_keys;
        self.right.visit_all(solution, &mut |row| match right_keys
            .keys_list_values(&row, solution, list)
        {
            Some(true) => proven = true,
            Some(false) => disproven = true,
            None => {}
        });
        if proven && !disproven {
            EditCoupling::HeldValues
        } else {
            EditCoupling::Coupled
        }
    }
}
