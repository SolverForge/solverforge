use super::super::{DenseRowStore, HandleMap, JoinedIdentity, RowHandle};
use super::{links::Links, AcceptAll, FilterPredicate, GroupedOperator, Operator, Pair, PairDelta};
use super::{ExplainOperator, RowOrigin};
use crate::api::analysis::EntityRef;
use crate::stream::joiner::plan::{CompileCondition, ExecutablePlan, IndexedPlan};
use std::marker::PhantomData;

mod incremental;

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
/// the plan matches and the row filter `F` accepts.
///
/// The filter runs when a pair is found, before the pair is retained, so a
/// rejected pair costs one predicate call and nothing else. A pair's filter
/// verdict is fixed while both of its input rows stay live, exactly as for a
/// `FilterNode` over the join.
pub struct JoinNode<S, L, R, P: IndexedPlan, F = AcceptAll> {
    left: L,
    right: R,
    plan: P,
    filter: F,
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
        Self::filtered(left, right, condition, AcceptAll)
    }
}

impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static, F>
    JoinNode<S, L, R, P, F>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
    F: for<'a> FilterPredicate<S, Pair<L::View<'a>, R::View<'a>>> + 'static,
{
    /// Creates the node, compiling `condition` into its plan and indexes, and
    /// retaining only the pairs `filter` accepts.
    pub fn filtered<C: CompileCondition<Plan = P>>(
        left: L,
        right: R,
        condition: C,
        filter: F,
    ) -> Self {
        let plan = condition.compile();
        let indexes = plan.new_indexes();
        Self {
            left,
            right,
            plan,
            filter,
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
}

impl<S, L, R, P: IndexedPlan, F> JoinNode<S, L, R, P, F> {
    /// Replaces the row filter of a node that holds no rows yet; fluent
    /// streams add their authored filter after the join is built.
    pub(crate) fn with_filter<G>(self, filter: G) -> JoinNode<S, L, R, P, G> {
        debug_assert!(self.rows.iter().next().is_none(), "filter set after rows");
        JoinNode {
            left: self.left,
            right: self.right,
            plan: self.plan,
            filter,
            indexes: self.indexes,
            rows: self.rows,
            left_live: self.left_live,
            right_live: self.right_live,
            change: self.change,
            left_outputs: self.left_outputs,
            right_outputs: self.right_outputs,
            child_l_removed: self.child_l_removed,
            child_l_inserted: self.child_l_inserted,
            child_r_removed: self.child_r_removed,
            child_r_inserted: self.child_r_inserted,
            marker: PhantomData,
        }
    }
}

impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static, F> Operator<S>
    for JoinNode<S, L, R, P, F>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
    F: for<'a> FilterPredicate<S, Pair<L::View<'a>, R::View<'a>>> + 'static,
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
                    if self.plan.right_candidate_matches(&left, &right) {
                        let row = Pair { left, right };
                        if self.filter.accepts(solution, &row) {
                            visitor(row);
                        }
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
        let left = self.left.handles();
        self.left_live.reserve(left.len());
        for &handle in &left {
            let row = self.left.resolve(solution, handle).expect("live left row");
            self.left_live.insert(handle, initial);
            self.plan.insert_left(&mut self.indexes, handle, &row);
        }
        let right = self.right.handles();
        self.right_live.reserve(right.len());
        for handle in right {
            let row = self
                .right
                .resolve(solution, handle)
                .expect("live right row");
            self.right_live.insert(handle, initial);
            self.plan.insert_right(&mut self.indexes, handle, &row);
        }
        for handle in left {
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

impl<S: 'static, L: GroupedOperator<S>, R: Operator<S>, P: IndexedPlan + 'static, F>
    GroupedOperator<S> for JoinNode<S, L, R, P, F>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
    F: for<'a> FilterPredicate<S, Pair<L::View<'a>, R::View<'a>>> + 'static,
{
    fn changed_group_count(&self) -> usize {
        self.left.changed_group_count()
    }
}

impl<S: 'static, L: ExplainOperator<S>, R: ExplainOperator<S>, P: IndexedPlan + 'static, F>
    ExplainOperator<S> for JoinNode<S, L, R, P, F>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
    F: for<'a> FilterPredicate<S, Pair<L::View<'a>, R::View<'a>>> + 'static,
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
