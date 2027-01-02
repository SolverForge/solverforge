use super::{ExplainOperator, Operator, PairDelta, RowOrigin};
use crate::api::analysis::EntityRef;
use crate::stream::joiner::plan::{CompileCondition, ExecutablePlan, IndexedPlan};
use crate::stream::relational::{FastSet, HandleMap, RowHandle};
use std::marker::PhantomData;

/// Semi/anti join over concrete row producers WITH a per-pair residual
/// predicate compiled into the plan. Matching pair rows are retained (the
/// residual plan's per-pair path); only left rows are published for scoring.
///
/// For a pure equality join (no residual predicate), use [`ExistenceNode`
/// (count-backed)] instead: it keeps no pair rows at all.
pub struct JoinerExistenceNode<S, L, R, P: IndexedPlan> {
    left: L,
    right: R,
    plan: P,
    indexes: P::Indexes,
    left_matches: HandleMap<Vec<RowHandle>>,
    right_matches: HandleMap<Vec<RowHandle>>,
    accepted: HandleMap<()>,
    /// Link buffers retired by an unlink, reused by the next link.
    ///
    /// A variable change retracts and re-inserts the changed row, so every
    /// maintained link is torn down and rebuilt on each event. Reusing the
    /// retired buffers keeps each row's link list in one allocation for the
    /// life of the search instead of one per event.
    retired: Vec<Vec<RowHandle>>,
    /// Per-event scratch, kept across events so no event allocates for it.
    changed: FastSet<RowHandle>,
    /// Child notification scratch (L/R, removed/inserted).
    child_l_removed: Vec<RowHandle>,
    child_l_inserted: Vec<RowHandle>,
    child_r_removed: Vec<RowHandle>,
    child_r_inserted: Vec<RowHandle>,
    exists: bool,
    marker: PhantomData<fn() -> S>,
}
impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static>
    JoinerExistenceNode<S, L, R, P>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
{
    /// Creates the node. A left row is published while some right row satisfies
    /// `condition` with it (`exists == true`), or while none does
    /// (`exists == false`).
    pub fn new<C: CompileCondition<Plan = P>>(
        left: L,
        right: R,
        condition: C,
        exists: bool,
    ) -> Self {
        let plan = condition.compile();
        let indexes = plan.new_indexes();
        Self {
            left,
            right,
            plan,
            indexes,
            left_matches: HandleMap::new(),
            right_matches: HandleMap::new(),
            accepted: HandleMap::new(),
            retired: Vec::new(),
            changed: FastSet::default(),
            child_l_removed: Vec::new(),
            child_l_inserted: Vec::new(),
            child_r_removed: Vec::new(),
            child_r_inserted: Vec::new(),
            exists,
            marker: PhantomData,
        }
    }
    /// One child notification into a reused scratch pair; `side` picks the
    /// left (0) or right (1) scratch buffers.
    fn child_call(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        retract: bool,
        side: usize,
    ) -> (Vec<RowHandle>, Vec<RowHandle>) {
        let (removed, inserted) = if side == 0 {
            (&mut self.child_l_removed, &mut self.child_l_inserted)
        } else {
            (&mut self.child_r_removed, &mut self.child_r_inserted)
        };
        removed.clear();
        inserted.clear();
        if side == 0 {
            if retract {
                self.left
                    .retract(solution, descriptor, index, removed, inserted);
            } else {
                self.left
                    .insert(solution, descriptor, index, removed, inserted);
            }
        } else if retract {
            self.right
                .retract(solution, descriptor, index, removed, inserted);
        } else {
            self.right
                .insert(solution, descriptor, index, removed, inserted);
        }
        (std::mem::take(removed), std::mem::take(inserted))
    }
    fn update(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        retract: bool,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        removed.clear();
        inserted.clear();
        let left = self.child_call(solution, descriptor, index, retract, 0);
        let right = self.child_call(solution, descriptor, index, retract, 1);
        self.apply_changes(
            solution,
            PairDelta {
                left_removed: &left.0,
                left_inserted: &left.1,
                right_removed: &right.0,
                right_inserted: &right.1,
            },
            removed,
            inserted,
        );
        (self.child_l_removed, self.child_l_inserted) = left;
        (self.child_r_removed, self.child_r_inserted) = right;
    }
    fn link(
        left_matches: &mut HandleMap<Vec<RowHandle>>,
        right_matches: &mut HandleMap<Vec<RowHandle>>,
        retired: &mut Vec<Vec<RowHandle>>,
        left: RowHandle,
        right: RowHandle,
    ) {
        if left_matches
            .get(left)
            .is_some_and(|matches| matches.contains(&right))
        {
            return;
        }
        left_matches
            .get_or_insert_with(left, || retired.pop().unwrap_or_default())
            .push(right);
        right_matches
            .get_or_insert_with(right, || retired.pop().unwrap_or_default())
            .push(left);
    }
    fn probe_left(&mut self, solution: &S, left: RowHandle) {
        let row = self
            .left
            .resolve(solution, left)
            .expect("live semi-join left row");
        for &right in self.plan.right_candidates(&self.indexes, &row).iter() {
            let r = self
                .right
                .resolve(solution, right)
                .expect("live semi-join candidate");
            if self.plan.right_candidate_matches(&row, &r) {
                Self::link(
                    &mut self.left_matches,
                    &mut self.right_matches,
                    &mut self.retired,
                    left,
                    right,
                );
            }
        }
    }
    fn probe_right(&mut self, solution: &S, right: RowHandle, changed: &mut FastSet<RowHandle>) {
        let row = self
            .right
            .resolve(solution, right)
            .expect("live semi-join right row");
        for &left in self.plan.left_candidates(&self.indexes, &row).iter() {
            let l = self
                .left
                .resolve(solution, left)
                .expect("live semi-join candidate");
            if self.plan.left_candidate_matches(&l, &row) {
                Self::link(
                    &mut self.left_matches,
                    &mut self.right_matches,
                    &mut self.retired,
                    left,
                    right,
                );
                changed.insert(left);
            }
        }
    }
    fn apply_changes(
        &mut self,
        solution: &S,
        delta: PairDelta<'_>,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        let mut changed = std::mem::take(&mut self.changed);
        changed.clear();
        for h in delta.left_removed.iter().copied() {
            self.plan.remove_left(&mut self.indexes, h);
            if let Some(mut matches) = self.left_matches.remove(h) {
                for r in matches.drain(..) {
                    if let Some(right) = self.right_matches.get_mut(r) {
                        right.retain(|l| *l != h);
                    }
                }
                self.retired.push(matches);
            }
            if self.accepted.remove(h).is_some() {
                removed.push(h);
            }
        }
        for h in delta.right_removed.iter().copied() {
            self.plan.remove_right(&mut self.indexes, h);
            let Some(mut matches) = self.right_matches.remove(h) else {
                continue;
            };
            for l in matches.drain(..) {
                if let Some(left) = self.left_matches.get_mut(l) {
                    left.retain(|r| *r != h);
                }
                changed.insert(l);
            }
            self.retired.push(matches);
        }
        for h in delta.left_inserted.iter().copied() {
            let row = self
                .left
                .resolve(solution, h)
                .expect("inserted semi-join left row");
            self.plan.insert_left(&mut self.indexes, h, &row);
        }
        // A new left row probes surviving right rows. New right rows then
        // probe every left row, so simultaneous insertions meet exactly once.
        for h in delta.left_inserted.iter().copied() {
            self.probe_left(solution, h);
            changed.insert(h);
        }
        for h in delta.right_inserted.iter().copied() {
            let row = self
                .right
                .resolve(solution, h)
                .expect("inserted semi-join right row");
            self.plan.insert_right(&mut self.indexes, h, &row);
        }
        for h in delta.right_inserted.iter().copied() {
            self.probe_right(solution, h, &mut changed);
        }
        for h in changed.drain() {
            if self.left.resolve(solution, h).is_none() {
                continue;
            }
            let matches = self.left_matches.get(h).is_some_and(|m| !m.is_empty());
            let accepted = matches == self.exists;
            let was_accepted = self.accepted.get(h).is_some();
            if accepted && !was_accepted {
                self.accepted.insert(h, ());
                inserted.push(h);
            } else if !accepted && was_accepted {
                self.accepted.remove(h);
                removed.push(h);
            }
        }
        self.changed = changed;
    }
}
impl<S: 'static, L: Operator<S>, R: Operator<S>, P: IndexedPlan + 'static> Operator<S>
    for JoinerExistenceNode<S, L, R, P>
where
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
{
    type View<'a> = L::View<'a>;
    type Evaluation = (L::Evaluation, R::Evaluation);
    fn prepare_evaluation(&self, solution: &S) -> Self::Evaluation {
        (
            self.left.prepare_evaluation(solution),
            self.right.prepare_evaluation(solution),
        )
    }
    fn visit_evaluation<'a>(
        &'a self,
        solution: &'a S,
        evaluation: &'a Self::Evaluation,
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        let mut indexes = self.plan.new_indexes();
        let mut right_rows = Vec::new();
        self.right
            .visit_evaluation(solution, &evaluation.1, &mut |row| {
                let h = RowHandle::new(right_rows.len() as u32, 0);
                self.plan.insert_right_transient(&mut indexes, h, &row);
                right_rows.push(row);
            });
        self.left
            .visit_evaluation(solution, &evaluation.0, &mut |left| {
                let matched = self.plan.right_candidates(&indexes, &left).iter().any(|h| {
                    self.plan
                        .right_candidate_matches(&left, &right_rows[h.slot() as usize])
                });
                if matched == self.exists {
                    visitor(left);
                }
            });
    }
    fn clear(&mut self) {
        self.left.clear();
        self.right.clear();
        self.indexes = self.plan.new_indexes();
        self.left_matches.clear();
        self.right_matches.clear();
        self.accepted.clear();
        self.retired.clear();
        self.changed.clear();
        self.child_l_removed.clear();
        self.child_l_inserted.clear();
        self.child_r_removed.clear();
        self.child_r_inserted.clear();
    }
    fn initialize(&mut self, solution: &S) {
        self.clear();
        self.left.initialize(solution);
        self.right.initialize(solution);
        let mut sink_removed = Vec::new();
        let mut sink_inserted = Vec::new();
        self.apply_changes(
            solution,
            PairDelta {
                left_removed: &[],
                left_inserted: &self.left.handles(),
                right_removed: &[],
                right_inserted: &self.right.handles(),
            },
            &mut sink_removed,
            &mut sink_inserted,
        );
    }
    fn handles(&self) -> Vec<RowHandle> {
        self.left
            .handles()
            .into_iter()
            .filter(|h| self.accepted.get(*h).is_some())
            .collect()
    }
    fn resolve<'a>(&'a self, solution: &'a S, h: RowHandle) -> Option<Self::View<'a>> {
        self.accepted.get(h)?;
        self.left.resolve(solution, h)
    }
    fn visit_provenance(&self, h: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        if self.accepted.get(h).is_some() {
            self.left.visit_provenance(h, visitor);
        }
    }
    fn retract(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        self.update(solution, descriptor, index, true, removed, inserted);
    }
    fn insert(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        self.update(solution, descriptor, index, false, removed, inserted);
    }
}

impl<S: 'static, L: ExplainOperator<S>, R: Operator<S>, P: IndexedPlan + 'static> ExplainOperator<S>
    for JoinerExistenceNode<S, L, R, P>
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
        self.left
            .explain(solution, row, origin.map(|(left, _)| left), entities);
    }
}

#[test]
fn residual_links_survive_two_sided_churn_and_reuse_notifications() {
    use crate::stream::collection_extract::{source, ChangeSource};
    use crate::stream::joiner::filtering;
    use crate::stream::relational::{operator::CollectionNode, Leaf};

    thread_local! { static PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    fn smaller(left: &Leaf<'_, usize>, right: &Leaf<'_, usize>) -> bool {
        PROBES.set(PROBES.get() + 1);
        left.entity < right.entity
    }
    let input = |binding| {
        CollectionNode::new(
            source(Vec::<usize>::as_slice, ChangeSource::Descriptor(0)),
            binding,
        )
    };
    for exists in [false, true] {
        let mut values = vec![1, 2, 3, 3];
        let mut node = JoinerExistenceNode::new(input(0), input(1), filtering(smaller), exists);
        PROBES.set(0);
        node.initialize(&values);
        assert_eq!(PROBES.replace(0), values.len() * values.len());
        let mut removed = Vec::new();
        let mut inserted = Vec::new();
        for (index, value) in [(2, 1), (3, 0), (0, 5), (1, 5)] {
            let before = node.handles().len();
            node.retract(&values, 0, index, &mut removed, &mut inserted);
            let during = before + inserted.len() - removed.len();
            assert_eq!(node.handles().len(), during);
            assert!(node.child_l_removed.capacity() > 0 && node.child_r_removed.capacity() > 0);
            values[index] = value;
            node.insert(&values, 0, index, &mut removed, &mut inserted);
            assert_eq!(PROBES.replace(0), 2 * values.len() - 1);
            assert!(node.child_l_inserted.capacity() > 0 && node.child_r_inserted.capacity() > 0);
            let mut actual: Vec<_> = node
                .handles()
                .into_iter()
                .map(|h| node.resolve(&values, h).unwrap().index)
                .collect();
            actual.sort_unstable();
            let expected: Vec<_> = values
                .iter()
                .enumerate()
                .filter_map(|(i, v)| (values.iter().any(|r| v < r) == exists).then_some(i))
                .collect();
            assert_eq!(actual, expected);
            assert_eq!(actual.len(), during + inserted.len() - removed.len());
        }
    }
}
