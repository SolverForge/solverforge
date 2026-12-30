use super::{group_view::Contributors, GroupView, GroupedOperator, Operator};
use super::{ExplainOperator, RowOrigin};
use crate::api::analysis::EntityRef;
use crate::stream::collector::{Accumulator, Collector};
use crate::stream::relational::{DenseRowStore, FastMap, HandleMap, RowHandle};
use solverforge_core::fast_hash::FastHasher;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

fn key_hash(key: &impl Hash) -> u64 {
    let mut hasher = FastHasher::default();
    key.hash(&mut hasher);
    hasher.finish()
}

struct Group<K, A> {
    key: K,
    accumulator: A,
    inputs: Vec<RowHandle>,
}
struct EvaluatedGroup<K, A> {
    key: K,
    accumulator: A,
    ordinals: Vec<usize>,
}
/// Concrete full-evaluation group owner; accumulators own all collected payloads.
#[doc(hidden)]
pub struct GroupEvaluation<E, K, A> {
    input: E,
    groups: Vec<EvaluatedGroup<K, A>>,
}
/// Group arbitrary input rows by a typed key, retaining exact collector tokens.
pub struct GroupNode<O, F, C, K, A: Accumulator<V, R>, V, R> {
    input: O,
    key: F,
    collector: C,
    groups: DenseRowStore<Group<K, A>>,
    by_hash: FastMap<u64, Vec<RowHandle>>,
    group_slots: HandleMap<(u64, usize)>,
    tokens: HandleMap<(RowHandle, A::Retraction, usize)>,
    rows: DenseRowStore<RowHandle>,
    output_of: HandleMap<RowHandle>,
    changed: Vec<RowHandle>,
    /// Groups the last `insert` or `retract` changed.
    changed_group_count: usize,
    // Sequence indexes replay swap removals interleaved with output replacements.
    sequence_removals: Vec<(usize, usize)>,
    /// Child notification scratch, reused across events.
    child_removed: Vec<RowHandle>,
    child_inserted: Vec<RowHandle>,
    marker: PhantomData<fn() -> (V, R)>,
}
impl<O, F, C, K, A: Accumulator<V, R>, V, R> GroupNode<O, F, C, K, A, V, R> {
    /// Groups the rows of `input` by `key`, accumulating each group with
    /// `collector`. Emits one row per non-empty group.
    pub fn new(input: O, key: F, collector: C) -> Self {
        Self {
            input,
            key,
            collector,
            groups: DenseRowStore::new(),
            by_hash: FastMap::default(),
            group_slots: HandleMap::new(),
            tokens: HandleMap::new(),
            rows: DenseRowStore::new(),
            output_of: HandleMap::new(),
            changed: Vec::new(),
            changed_group_count: 0,
            sequence_removals: Vec::new(),
            child_removed: Vec::new(),
            child_inserted: Vec::new(),
            marker: PhantomData,
        }
    }
    pub(crate) fn append_active_sequences<S: 'static>(
        &self,
        descriptor: usize,
        output: RowHandle,
        members: &mut Vec<crate::SequenceMember>,
    ) -> usize
    where
        O: Operator<S>,
    {
        let id = *self.rows.get(output).expect("active group");
        1 + self.append_group::<S>(id, descriptor, members)
    }

    pub(crate) fn sequence_removals(&self) -> &[(usize, usize)] {
        &self.sequence_removals
    }

    fn append_group<S: 'static>(
        &self,
        id: RowHandle,
        descriptor: usize,
        members: &mut Vec<crate::SequenceMember>,
    ) -> usize
    where
        O: Operator<S>,
    {
        let mut visited = 0;
        let group = self.groups.get(id).expect("live group");
        let group_start = members.len();
        for &input in &group.inputs {
            visited += 1;
            let (_, token, _) = self.tokens.get(input).expect("retained group token");
            let mut source = None;
            let mut ambiguous = false;
            self.input.visit_provenance(input, &mut |_, d, row| {
                if d != descriptor || source.replace(row).is_some() {
                    ambiguous = true;
                }
            });
            match (source, A::sequence_point(token)) {
                (Some(row), Some(point)) if !ambiguous => members.push(crate::SequenceMember {
                    group_start,
                    row,
                    point,
                }),
                _ => {
                    members.truncate(group_start);
                    break;
                }
            }
        }
        visited
    }

    fn apply_changes<S: 'static>(
        &mut self,
        solution: &S,
        input_removed: &[RowHandle],
        input_inserted: &[RowHandle],
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) where
        O: Operator<S>,
        F: for<'a> Fn(&O::View<'a>) -> K,
        for<'a> C: Collector<O::View<'a>, Value = V, Result = R, Accumulator = A>,
        K: Eq + Hash,
    {
        let mut changed = std::mem::take(&mut self.changed);
        changed.clear();
        for h in input_removed.iter().copied() {
            if let Some((group, token, position)) = self.tokens.remove(h) {
                let g = self
                    .groups
                    .get_mut(group)
                    .expect("retained contributor group");
                g.accumulator.retract(token);
                debug_assert_eq!(g.inputs[position], h);
                g.inputs.swap_remove(position);
                if let Some(&moved) = g.inputs.get(position) {
                    self.tokens
                        .get_mut(moved)
                        .expect("moved contributor token")
                        .2 = position;
                }
                if !changed.contains(&group) {
                    changed.push(group);
                }
            }
        }
        for h in input_inserted.iter().copied() {
            assert!(
                self.tokens.get(h).is_none(),
                "duplicate grouped contributor"
            );
            let row = self
                .input
                .resolve(solution, h)
                .expect("inserted group input");
            let key = (self.key)(&row);
            let hash = key_hash(&key);
            let existing = self.by_hash.get(&hash).and_then(|bucket| {
                bucket
                    .iter()
                    .copied()
                    .find(|h| self.groups.get(*h).expect("indexed group").key == key)
            });
            let group = if let Some(group) = existing {
                group
            } else {
                let bucket = self.by_hash.entry(hash).or_default();
                let group = self.groups.insert(Group {
                    key,
                    accumulator: self.collector.create_accumulator(),
                    inputs: Vec::new(),
                });
                bucket.push(group);
                self.group_slots.insert(group, (hash, bucket.len() - 1));
                group
            };
            let g = self.groups.get_mut(group).expect("live insertion group");
            let token = g.accumulator.accumulate(self.collector.extract(row));
            let position = g.inputs.len();
            g.inputs.push(h);
            self.tokens.insert(h, (group, token, position));
            if !changed.contains(&group) {
                changed.push(group);
            }
        }
        // Publish exactly one final replacement per group after all contributors update.
        self.sequence_removals.clear();
        for group in changed.iter().copied() {
            if let Some(output) = self.output_of.remove(group) {
                if A::tracks_sequence_points() {
                    let position = self.rows.resolve(output).expect("live group output");
                    self.sequence_removals.push((inserted.len(), position));
                }
                self.rows.retract(output);
                removed.push(output);
            }
            let g = self.groups.get(group).expect("changed group");
            if g.inputs.is_empty() {
                let (hash, position) = self.group_slots.remove(group).expect("retained group slot");
                let bucket = self.by_hash.get_mut(&hash).expect("retained group bucket");
                debug_assert_eq!(bucket[position], group);
                bucket.swap_remove(position);
                if let Some(&moved) = bucket.get(position) {
                    self.group_slots.insert(moved, (hash, position));
                }
                if bucket.is_empty() {
                    self.by_hash.remove(&hash);
                }
                self.groups.retract(group);
            } else {
                let output = self.rows.insert(group);
                self.output_of.insert(group, output);
                inserted.push(output);
            }
        }
        self.changed_group_count = changed.len();
        changed.clear();
        self.changed = changed;
    }
}
impl<S: 'static, O, F, C, K, A, V: 'static, R: 'static> Operator<S>
    for GroupNode<O, F, C, K, A, V, R>
where
    O: Operator<S>,
    F: for<'a> Fn(&O::View<'a>) -> K + 'static,
    for<'a> C: Collector<O::View<'a>, Value = V, Result = R, Accumulator = A> + 'static,
    K: Eq + Hash + 'static,
    A: Accumulator<V, R> + 'static,
{
    type View<'a> = GroupView<'a, S, O, K, A, V, R>;
    type Evaluation = GroupEvaluation<O::Evaluation, K, A>;
    fn prepare_evaluation(&self, solution: &S) -> Self::Evaluation {
        let input = self.input.prepare_evaluation(solution);
        let mut groups: Vec<EvaluatedGroup<K, A>> = Vec::new();
        let mut by_hash: FastMap<u64, Vec<usize>> = FastMap::default();
        let mut ordinal = 0;
        self.input.visit_evaluation(solution, &input, &mut |row| {
            let key = (self.key)(&row);
            let hash = key_hash(&key);
            let bucket = by_hash.entry(hash).or_default();
            let index = match bucket.iter().copied().find(|i| groups[*i].key == key) {
                Some(index) => index,
                None => {
                    let index = groups.len();
                    groups.push(EvaluatedGroup {
                        key,
                        accumulator: self.collector.create_accumulator(),
                        ordinals: Vec::new(),
                    });
                    bucket.push(index);
                    index
                }
            };
            groups[index]
                .accumulator
                .accumulate(self.collector.extract(row));
            groups[index].ordinals.push(ordinal);
            ordinal += 1;
        });
        GroupEvaluation { input, groups }
    }
    fn visit_evaluation<'a>(
        &'a self,
        _solution: &'a S,
        evaluation: &'a Self::Evaluation,
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        for group in &evaluation.groups {
            visitor(GroupView {
                key: &group.key,
                accumulator: &group.accumulator,
                contributors: Contributors::Evaluation(&evaluation.input, &group.ordinals),
                marker: PhantomData,
            });
        }
    }
    fn clear(&mut self) {
        self.input.clear();
        self.groups.clear();
        self.by_hash.clear();
        self.group_slots.clear();
        self.tokens.clear();
        self.rows.clear();
        self.output_of.clear();
        self.changed.clear();
        self.changed_group_count = 0;
        self.sequence_removals.clear();
        self.child_removed.clear();
        self.child_inserted.clear();
    }
    #[inline(always)]
    fn initialize(&mut self, solution: &S) {
        self.clear();
        self.input.initialize(solution);
        let inserted = self.input.handles();
        self.tokens.reserve(inserted.len());
        let mut sink_removed = Vec::new();
        let mut sink_inserted = Vec::new();
        self.apply_changes(
            solution,
            &[],
            &inserted,
            &mut sink_removed,
            &mut sink_inserted,
        );
    }
    fn handles(&self) -> Vec<RowHandle> {
        self.rows.iter().map(|(h, _)| h).collect()
    }
    fn resolve<'a>(&'a self, _solution: &'a S, h: RowHandle) -> Option<Self::View<'a>> {
        let group = self.groups.get(*self.rows.get(h)?)?;
        Some(GroupView {
            key: &group.key,
            accumulator: &group.accumulator,
            contributors: Contributors::Retained(&group.inputs),
            marker: PhantomData,
        })
    }
    fn visit_provenance(&self, h: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        if let Some(group) = self.rows.get(h).and_then(|g| self.groups.get(*g)) {
            for &input in &group.inputs {
                self.input.visit_provenance(input, visitor);
            }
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
        let mut in_removed = std::mem::take(&mut self.child_removed);
        let mut in_inserted = std::mem::take(&mut self.child_inserted);
        in_removed.clear();
        in_inserted.clear();
        self.input.retract(
            solution,
            descriptor,
            index,
            &mut in_removed,
            &mut in_inserted,
        );
        self.apply_changes(solution, &in_removed, &in_inserted, removed, inserted);
        self.child_removed = in_removed;
        self.child_inserted = in_inserted;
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
        let mut in_removed = std::mem::take(&mut self.child_removed);
        let mut in_inserted = std::mem::take(&mut self.child_inserted);
        in_removed.clear();
        in_inserted.clear();
        self.input.insert(
            solution,
            descriptor,
            index,
            &mut in_removed,
            &mut in_inserted,
        );
        self.apply_changes(solution, &in_removed, &in_inserted, removed, inserted);
        self.child_removed = in_removed;
        self.child_inserted = in_inserted;
    }
}

impl<S: 'static, O, F, C, K, A, V: 'static, R: 'static> GroupedOperator<S>
    for GroupNode<O, F, C, K, A, V, R>
where
    O: Operator<S>,
    F: for<'a> Fn(&O::View<'a>) -> K + 'static,
    for<'a> C: Collector<O::View<'a>, Value = V, Result = R, Accumulator = A> + 'static,
    K: Eq + Hash + 'static,
    A: Accumulator<V, R> + 'static,
{
    fn append_sequence_groups(
        &self,
        descriptor: usize,
        mut penalized: impl FnMut(RowHandle) -> bool,
        members: &mut Vec<crate::SequenceMember>,
    ) -> usize {
        if !A::tracks_sequence_points() {
            return 0;
        }
        let mut visited = 0;
        for (output, id) in self.rows.iter() {
            visited += 1;
            if !penalized(output) {
                continue;
            }
            visited += self.append_group::<S>(*id, descriptor, members);
        }
        visited
    }
    fn changed_group_count(&self) -> usize {
        self.changed_group_count
    }
}

impl<S: 'static, O, F, C, K, A, V: 'static, R: 'static> ExplainOperator<S>
    for GroupNode<O, F, C, K, A, V, R>
where
    O: ExplainOperator<S>,
    F: for<'a> Fn(&O::View<'a>) -> K + 'static,
    for<'a> C: Collector<O::View<'a>, Value = V, Result = R, Accumulator = A> + 'static,
    K: Eq + Hash + 'static,
    A: Accumulator<V, R> + 'static,
{
    /// A group is explained by the input rows that contribute to it, in
    /// contribution order; the view itself records them.
    fn explain(
        &self,
        solution: &S,
        row: &Self::View<'_>,
        _origin: RowOrigin<'_, Self::Evaluation>,
        entities: &mut Vec<EntityRef>,
    ) {
        match row.contributors {
            Contributors::Retained(handles) => {
                for &handle in handles {
                    let contributor = self
                        .input
                        .resolve(solution, handle)
                        .expect("live group contributor");
                    self.input.explain(
                        solution,
                        &contributor,
                        RowOrigin::Retained(handle),
                        entities,
                    );
                }
            }
            Contributors::Evaluation(evaluation, ordinals) => {
                let mut ordinal = 0;
                self.input
                    .visit_evaluation(solution, evaluation, &mut |contributor| {
                        if ordinals.contains(&ordinal) {
                            self.input.explain(
                                solution,
                                &contributor,
                                RowOrigin::Evaluation(evaluation),
                                entities,
                            );
                        }
                        ordinal += 1;
                    });
            }
        }
    }
}
