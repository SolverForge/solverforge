use super::super::{DenseRowStore, HandleMap, JoinedIdentity, RowHandle};
use super::{links::Links, GroupedOperator, Operator, Pair, PairDelta};
use super::{ExplainOperator, RowOrigin};
use crate::api::analysis::EntityRef;
use crate::stream::joiner::plan::{CompileCondition, ExecutablePlan, IndexedPlan};
use std::marker::PhantomData;

struct JoinedRow {
    identity: JoinedIdentity,
    left_position: usize,
    right_position: usize,
}

/// The change that last inserted a live input row.
///
/// A pair is emitted twice in one change only when both of its rows were
/// inserted by that change: the left probe already paired the left row with
/// every indexed right row, so the right probe skips left rows stamped with
/// the current change. A row already live when it is inserted again keeps its
/// older stamp and is neither indexed nor probed a second time.
#[derive(Clone, Copy)]
struct Inserted {
    change: u64,
    probed: bool,
}

/// Join of two operators under a compiled plan `P`: one row per left/right pair
/// the plan matches.
pub struct JoinNode<S, L, R, P: IndexedPlan> {
    left: L,
    right: R,
    plan: P,
    indexes: P::Indexes,
    rows: DenseRowStore<JoinedRow>,
    left_live: HandleMap<Inserted>,
    right_live: HandleMap<Inserted>,
    change: u64,
    left_outputs: Links<RowHandle>,
    right_outputs: Links<RowHandle>,
    /// Child notification scratch, reused across events (L/R, removed/inserted).
    child_l_removed: Vec<RowHandle>,
    child_l_inserted: Vec<RowHandle>,
    child_r_removed: Vec<RowHandle>,
    child_r_inserted: Vec<RowHandle>,
    marker: PhantomData<fn() -> S>,
}

impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static> JoinNode<S, L, R, P>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
{
    /// Creates the node, compiling `condition` into its plan and indexes.
    pub fn new<C: CompileCondition<Plan = P>>(left: L, right: R, condition: C) -> Self {
        let plan = condition.compile();
        let indexes = plan.new_indexes();
        Self {
            left,
            right,
            plan,
            indexes,
            rows: DenseRowStore::new(),
            left_live: HandleMap::new(),
            right_live: HandleMap::new(),
            change: 0,
            left_outputs: Links::new(),
            right_outputs: Links::new(),
            child_l_removed: Vec::new(),
            child_l_inserted: Vec::new(),
            child_r_removed: Vec::new(),
            child_r_inserted: Vec::new(),
            marker: PhantomData,
        }
    }
    fn apply_changes(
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
}

impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static> JoinNode<S, L, R, P>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
{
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
    fn probe_left(&mut self, solution: &S, left: RowHandle, deltas: &mut impl FnMut(RowHandle)) {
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
            if !self.plan.candidate_matches(&lv, &rv) {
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
            if !self.plan.candidate_matches(&lv, &rv) {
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

impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static> Operator<S>
    for JoinNode<S, L, R, P>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
{
    type View<'a> = Pair<L::View<'a>, R::View<'a>>;
    type Evaluation = (L::Evaluation, R::Evaluation);
    #[inline]
    fn prepare_evaluation(&self, solution: &S) -> Self::Evaluation {
        (
            self.left.prepare_evaluation(solution),
            self.right.prepare_evaluation(solution),
        )
    }
    #[inline]
    fn visit_evaluation<'a>(
        &'a self,
        solution: &'a S,
        evaluation: &'a Self::Evaluation,
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        let mut indexes = self.plan.new_indexes();
        // Evaluation has no retractions or slot reuse: ordinals are sufficient.
        // Keep generational storage only for retained rows across notifications.
        let mut right_rows = Vec::new();
        self.right
            .visit_evaluation(solution, &evaluation.1, &mut |right| {
                let handle = RowHandle::new(right_rows.len() as u32, 0);
                right_rows.push(right);
                self.plan
                    .insert_right_transient(&mut indexes, handle, &right);
            });
        self.left
            .visit_evaluation(solution, &evaluation.0, &mut |left| {
                for &handle in self.plan.right_candidates(&indexes, &left).iter() {
                    let right = right_rows[handle.slot() as usize];
                    if self.plan.candidate_matches(&left, &right) {
                        visitor(Pair { left, right });
                    }
                }
            });
    }
    fn clear(&mut self) {
        self.left.clear();
        self.right.clear();
        self.indexes = self.plan.new_indexes();
        self.rows.clear();
        self.left_live.clear();
        self.right_live.clear();
        self.change = 0;
        self.left_outputs.clear();
        self.right_outputs.clear();
        self.child_l_removed.clear();
        self.child_l_inserted.clear();
        self.child_r_removed.clear();
        self.child_r_inserted.clear();
    }
    #[inline(always)]
    fn initialize(&mut self, solution: &S) {
        self.left.initialize(solution);
        self.right.initialize(solution);
        self.indexes = self.plan.new_indexes();
        self.rows.clear();
        self.left_live.clear();
        self.right_live.clear();
        self.change = 0;
        self.left_outputs.clear();
        self.right_outputs.clear();
        let initial = Inserted {
            change: 0,
            probed: true,
        };
        for handle in self.left.handles() {
            let row = self.left.resolve(solution, handle).expect("live left row");
            self.left_live.insert(handle, initial);
            self.plan.insert_left(&mut self.indexes, handle, &row);
        }
        for handle in self.right.handles() {
            let row = self
                .right
                .resolve(solution, handle)
                .expect("live right row");
            self.right_live.insert(handle, initial);
            self.plan.insert_right(&mut self.indexes, handle, &row);
        }
        for handle in self.left.handles() {
            self.probe_left(solution, handle, &mut |_| {});
        }
    }
    fn handles(&self) -> Vec<RowHandle> {
        self.rows.iter().map(|(h, _)| h).collect()
    }
    fn resolve<'a>(&'a self, solution: &'a S, handle: RowHandle) -> Option<Self::View<'a>> {
        let identity = self.rows.get(handle)?.identity;
        Some(Pair {
            left: self.left.resolve(solution, identity.left())?,
            right: self.right.resolve(solution, identity.right())?,
        })
    }
    fn visit_provenance(&self, handle: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        if let Some(row) = self.rows.get(handle) {
            let identity = row.identity;
            self.left.visit_provenance(identity.left(), visitor);
            self.right.visit_provenance(identity.right(), visitor);
        }
    }
    #[inline(always)]
    fn retract(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        removed.clear();
        inserted.clear();
        let mut lm = std::mem::take(&mut self.child_l_removed);
        let mut li = std::mem::take(&mut self.child_l_inserted);
        lm.clear();
        li.clear();
        self.left
            .retract(solution, descriptor, index, &mut lm, &mut li);
        let mut rm = std::mem::take(&mut self.child_r_removed);
        let mut ri = std::mem::take(&mut self.child_r_inserted);
        rm.clear();
        ri.clear();
        self.right
            .retract(solution, descriptor, index, &mut rm, &mut ri);
        self.apply_changes(
            solution,
            PairDelta {
                left_removed: &lm,
                left_inserted: &li,
                right_removed: &rm,
                right_inserted: &ri,
            },
            removed,
            inserted,
        );
        self.child_l_removed = lm;
        self.child_l_inserted = li;
        self.child_r_removed = rm;
        self.child_r_inserted = ri;
    }
    #[inline(always)]
    fn insert(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        removed.clear();
        inserted.clear();
        let mut lm = std::mem::take(&mut self.child_l_removed);
        let mut li = std::mem::take(&mut self.child_l_inserted);
        lm.clear();
        li.clear();
        self.left
            .insert(solution, descriptor, index, &mut lm, &mut li);
        let mut rm = std::mem::take(&mut self.child_r_removed);
        let mut ri = std::mem::take(&mut self.child_r_inserted);
        rm.clear();
        ri.clear();
        self.right
            .insert(solution, descriptor, index, &mut rm, &mut ri);
        self.apply_changes(
            solution,
            PairDelta {
                left_removed: &lm,
                left_inserted: &li,
                right_removed: &rm,
                right_inserted: &ri,
            },
            removed,
            inserted,
        );
        self.child_l_removed = lm;
        self.child_l_inserted = li;
        self.child_r_removed = rm;
        self.child_r_inserted = ri;
    }
}

impl<S: 'static, L: GroupedOperator<S>, R: Operator<S>, P: IndexedPlan + 'static> GroupedOperator<S>
    for JoinNode<S, L, R, P>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
{
    fn changed_group_count(&self) -> usize {
        self.left.changed_group_count()
    }
}

impl<S: 'static, L: ExplainOperator<S>, R: ExplainOperator<S>, P: IndexedPlan + 'static>
    ExplainOperator<S> for JoinNode<S, L, R, P>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
{
    fn explain(
        &self,
        solution: &S,
        row: &Self::View<'_>,
        origin: RowOrigin<'_, Self::Evaluation>,
        entities: &mut Vec<EntityRef>,
    ) {
        let (left, right) = match origin {
            RowOrigin::Retained(handle) => {
                let Some(joined) = self.rows.get(handle) else {
                    return;
                };
                (
                    RowOrigin::Retained(joined.identity.left()),
                    RowOrigin::Retained(joined.identity.right()),
                )
            }
            RowOrigin::Evaluation((left, right)) => {
                (RowOrigin::Evaluation(left), RowOrigin::Evaluation(right))
            }
        };
        self.left.explain(solution, &row.left, left, entities);
        self.right.explain(solution, &row.right, right, entities);
    }
}
