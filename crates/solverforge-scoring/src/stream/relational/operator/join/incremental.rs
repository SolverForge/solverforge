//! Incremental maintenance of a join's retained pairs.

use super::{Inserted, JoinNode, JoinedRow};
use crate::stream::joiner::plan::{ExecutablePlan, IndexedPlan};
use crate::stream::relational::operator::{
    links::Links, FilterPredicate, Operator, Pair, PairDelta,
};
use crate::stream::relational::{DenseRowStore, HandleMap, JoinedIdentity, RowHandle};

impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static, F>
    JoinNode<S, L, R, P, F>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
    F: for<'a> FilterPredicate<S, Pair<L::View<'a>, R::View<'a>>> + 'static,
{
    pub(super) fn apply_changes(
        &mut self,
        solution: &S,
        delta: PairDelta<'_>,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        let PairDelta {
            left_removed,
            left_inserted,
            right_removed,
            right_inserted,
        } = delta;
        for handle in left_removed.iter().copied() {
            self.plan.remove_left(&mut self.indexes, handle);
            self.left_live.remove(handle);
            if let Some(mut outputs) = self.left_outputs.take(handle) {
                for output in outputs.drain(..) {
                    if self.rows.get(output).is_some() {
                        self.remove_output(output);
                        removed.push(output);
                    }
                }
                self.left_outputs.restore(handle, outputs);
            }
        }
        for handle in right_removed.iter().copied() {
            self.plan.remove_right(&mut self.indexes, handle);
            self.right_live.remove(handle);
            if let Some(mut outputs) = self.right_outputs.take(handle) {
                for output in outputs.drain(..) {
                    if self.rows.get(output).is_some() {
                        self.remove_output(output);
                        removed.push(output);
                    }
                }
                self.right_outputs.restore(handle, outputs);
            }
        }
        if left_inserted.is_empty() && right_inserted.is_empty() {
            return;
        }
        self.change += 1;
        let change = self.change;
        let fresh = Inserted {
            change,
            probed: false,
        };
        for handle in left_inserted.iter().copied() {
            if self.left_live.get(handle).is_some() {
                continue;
            }
            self.left_live.insert(handle, fresh);
            let row = self
                .left
                .resolve(solution, handle)
                .expect("inserted left row");
            self.plan.insert_left(&mut self.indexes, handle, &row);
        }
        for handle in right_inserted.iter().copied() {
            if self.right_live.get(handle).is_some() {
                continue;
            }
            self.right_live.insert(handle, fresh);
            let row = self
                .right
                .resolve(solution, handle)
                .expect("inserted right row");
            self.plan.insert_right(&mut self.indexes, handle, &row);
        }
        for handle in left_inserted.iter().copied() {
            if Self::take_probe(&mut self.left_live, handle, change) {
                self.probe_left(solution, handle, &mut |h| inserted.push(h));
            }
        }
        for handle in right_inserted.iter().copied() {
            if Self::take_probe(&mut self.right_live, handle, change) {
                self.probe_right(solution, handle, change, &mut |h| inserted.push(h));
            }
        }
    }
    /// Whether `handle` was inserted by `change` and not yet probed; marks it
    /// probed so a handle listed twice in one change probes once.
    #[inline]
    fn take_probe(live: &mut HandleMap<Inserted>, handle: RowHandle, change: u64) -> bool {
        match live.get_mut(handle) {
            Some(stamp) if stamp.change == change && !stamp.probed => {
                stamp.probed = true;
                true
            }
            _ => false,
        }
    }
    fn remove_output(&mut self, handle: RowHandle) {
        if let Some(row) = self.rows.retract(handle) {
            if let Some(moved) =
                self.left_outputs
                    .remove_link(row.identity.left(), handle, row.left_position)
            {
                self.rows
                    .get_mut(moved)
                    .expect("moved left output")
                    .left_position = row.left_position;
            }
            if let Some(moved) =
                self.right_outputs
                    .remove_link(row.identity.right(), handle, row.right_position)
            {
                self.rows
                    .get_mut(moved)
                    .expect("moved right output")
                    .right_position = row.right_position;
            }
        }
    }

    fn emit_output(
        rows: &mut DenseRowStore<JoinedRow>,
        left_outputs: &mut Links<RowHandle>,
        right_outputs: &mut Links<RowHandle>,
        left: RowHandle,
        right: RowHandle,
    ) -> RowHandle {
        let identity = JoinedIdentity::new(left, right, 0);
        let left_bucket = left_outputs.bucket(left);
        let right_bucket = right_outputs.bucket(right);
        let handle = rows.insert(JoinedRow {
            identity,
            left_position: left_bucket.len(),
            right_position: right_bucket.len(),
        });
        left_bucket.push(handle);
        right_bucket.push(handle);
        handle
    }
    #[inline(always)]
    pub(super) fn probe_left(
        &mut self,
        solution: &S,
        left: RowHandle,
        deltas: &mut impl FnMut(RowHandle),
    ) {
        let candidates = {
            let Some(row) = self.left.resolve(solution, left) else {
                return;
            };
            self.plan.right_candidates(&self.indexes, &row)
        };
        for &right in candidates.iter() {
            let lv = self.left.resolve(solution, left).expect("live probe row");
            let rv = self
                .right
                .resolve(solution, right)
                .expect("live candidate row");
            if !self.plan.right_candidate_matches(&lv, &rv) {
                continue;
            }
            let row = Pair {
                left: lv,
                right: rv,
            };
            if !self.filter.accepts(solution, &row) {
                continue;
            }
            deltas(Self::emit_output(
                &mut self.rows,
                &mut self.left_outputs,
                &mut self.right_outputs,
                left,
                right,
            ));
        }
    }
    #[inline(always)]
    fn probe_right(
        &mut self,
        solution: &S,
        right: RowHandle,
        change: u64,
        deltas: &mut impl FnMut(RowHandle),
    ) {
        let candidates = {
            let Some(row) = self.right.resolve(solution, right) else {
                return;
            };
            self.plan.left_candidates(&self.indexes, &row)
        };
        for &left in candidates.iter() {
            // The left probe of this change already emitted this pair.
            if self
                .left_live
                .get(left)
                .is_some_and(|stamp| stamp.change == change)
            {
                continue;
            }
            let lv = self
                .left
                .resolve(solution, left)
                .expect("live candidate row");
            let rv = self.right.resolve(solution, right).expect("live probe row");
            if !self.plan.left_candidate_matches(&lv, &rv) {
                continue;
            }
            let row = Pair {
                left: lv,
                right: rv,
            };
            if !self.filter.accepts(solution, &row) {
                continue;
            }
            deltas(Self::emit_output(
                &mut self.rows,
                &mut self.left_outputs,
                &mut self.right_outputs,
                left,
                right,
            ));
        }
    }
}
