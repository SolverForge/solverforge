//! Self-join uniqueness operator.
//!
//! Same-source n-ary streams enumerate unique ordered combinations within one
//! collection: every binding shares a key, and each row is one increasing source-
//! index tuple of a fixed arity. This node owns that policy concretely so the
//! self-join terminals score through the generic `OperatorTerminal`.
//!
//! The view is `[Leaf<'a, A>; N]` in canonical index order. Retention stores
//! input handle tuples; identities resolve on demand, and provenance falls out of
//! each member's own provenance.

use super::links::Links;
use super::{AcceptAll, FilterPredicate, Operator};
use super::{ExplainOperator, RowOrigin};
use crate::api::analysis::EntityRef;
use crate::stream::key_extract::KeyExtract;
use crate::stream::relational::{DenseRowStore, FastMap, HandleMap, Leaf, RowHandle};
use std::marker::PhantomData;

/// Enumerates every increasing `N`-combination of `items` (already index-sorted).
fn all_combinations<T: Copy, const N: usize>(items: &[T], mut emit: impl FnMut([T; N])) {
    let mut buf: [Option<T>; N] = [None; N];
    fn rec<T: Copy, const N: usize>(
        items: &[T],
        start: usize,
        depth: usize,
        buf: &mut [Option<T>; N],
        emit: &mut impl FnMut([T; N]),
    ) {
        if depth == N {
            emit(std::array::from_fn(|i| buf[i].expect("filled")));
            return;
        }
        for i in start..items.len() {
            buf[depth] = Some(items[i]);
            rec(items, i + 1, depth + 1, buf, emit);
        }
    }
    rec(items, 0, 0, &mut buf, &mut emit);
}

/// Enumerates every increasing `N`-combination of `items` that contains
/// `items[target]`, keeping canonical index order. `items` is index-sorted.
fn combinations_with<T: Copy, const N: usize>(
    items: &[T],
    target: usize,
    mut emit: impl FnMut([T; N]),
) {
    fn rec<T: Copy, const N: usize>(
        items: &[T],
        target: usize,
        start: usize,
        depth: usize,
        picks: &mut [usize; N],
        emit: &mut impl FnMut([T; N]),
    ) {
        if depth + 1 == N {
            let mut ordered = [target; N];
            let mut placed = false;
            let mut at = 0;
            for &pick in &picks[..N - 1] {
                if !placed && target < pick {
                    ordered[at] = target;
                    at += 1;
                    placed = true;
                }
                ordered[at] = pick;
                at += 1;
            }
            emit(std::array::from_fn(|i| items[ordered[i]]));
            return;
        }
        for position in start..items.len() {
            if position == target {
                continue;
            }
            picks[depth] = position;
            rec(items, target, position + 1, depth + 1, picks, emit);
        }
    }
    let mut picks = [0; N];
    rec(items, target, 0, 0, &mut picks, &mut emit);
}

/// One retained combination: its member handles in index order, and the
/// position of this row in each member's link list.
struct SelfRow<const N: usize> {
    tuple: [RowHandle; N],
    positions: [usize; N],
}

/// Same-collection join of arity `N`: one row per increasing index
/// combination of `N` input rows whose keys `KE` are equal and that the row
/// filter `F` accepts.
///
/// The view is `[Leaf<'a, A>; N]` in index order. The filter runs when a
/// combination is found, before it is retained, so a rejected combination is
/// never stored.
pub struct SelfJoinNode<S, A, O, K, KE, const N: usize, F = AcceptAll> {
    input: O,
    key: KE,
    filter: F,
    /* Key bucket: source index plus handle, kept sorted by index. */
    by_key: FastMap<K, Vec<(usize, RowHandle)>>,
    /// Retained key and source index of each live input row, so retraction
    /// finds its bucket entry without re-deriving the key.
    members: HandleMap<(K, usize)>,
    /// Emptied buckets, reused by the next new key.
    retired: Vec<Vec<(usize, RowHandle)>>,
    rows: DenseRowStore<SelfRow<N>>,
    of_input: Links<RowHandle>,
    /// Bucket handles of the row being inserted, reused across events.
    bucket_scratch: Vec<RowHandle>,
    /// Child notification scratch, reused across events.
    child_removed: Vec<RowHandle>,
    child_inserted: Vec<RowHandle>,
    marker: PhantomData<fn() -> (S, A)>,
}

impl<S, A, O, K, KE, const N: usize> SelfJoinNode<S, A, O, K, KE, N> {
    /// Creates the node over `input`, keying rows with `key`.
    pub fn new(input: O, key: KE) -> Self {
        Self::filtered(input, key, AcceptAll)
    }
}

impl<S, A, O, K, KE, const N: usize, F> SelfJoinNode<S, A, O, K, KE, N, F> {
    /// Creates the node over `input`, keying rows with `key` and retaining
    /// only the combinations `filter` accepts.
    pub fn filtered(input: O, key: KE, filter: F) -> Self {
        Self {
            input,
            key,
            filter,
            by_key: FastMap::default(),
            members: HandleMap::new(),
            retired: Vec::new(),
            rows: DenseRowStore::new(),
            of_input: Links::new(),
            bucket_scratch: Vec::new(),
            child_removed: Vec::new(),
            child_inserted: Vec::new(),
            marker: PhantomData,
        }
    }
}

impl<S, A, O, K, KE, const N: usize, F> Operator<S> for SelfJoinNode<S, A, O, K, KE, N, F>
where
    S: Send + Sync + 'static,
    A: 'static,
    O: Operator<S>,
    for<'a> O: Operator<S, View<'a> = Leaf<'a, A>>,
    K: Eq + std::hash::Hash + Clone + Send + Sync + 'static,
    KE: KeyExtract<S, A, K> + 'static,
    F: for<'a> FilterPredicate<S, [Leaf<'a, A>; N]> + 'static,
{
    type View<'a> = [Leaf<'a, A>; N];
    type Evaluation = O::Evaluation;

    #[inline]
    fn prepare_evaluation(&self, solution: &S) -> Self::Evaluation {
        self.input.prepare_evaluation(solution)
    }

    fn visit_evaluation<'a>(
        &'a self,
        solution: &'a S,
        evaluation: &'a Self::Evaluation,
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        // Stream the input's own evaluation; bucket by key, then enumerate.
        let mut buckets: FastMap<K, Vec<Leaf<'a, A>>> = FastMap::default();
        self.input
            .visit_evaluation(solution, evaluation, &mut |leaf: Leaf<'a, A>| {
                let key = self.key.extract(solution, leaf.entity, leaf.index);
                buckets.entry(key).or_default().push(leaf);
            });
        for bucket in buckets.values_mut() {
            bucket.sort_unstable_by_key(|leaf| leaf.index);
            let mut found: Vec<[Leaf<'a, A>; N]> = Vec::new();
            all_combinations(bucket, |tuple| found.push(tuple));
            for tuple in found {
                if self.filter.accepts(solution, &tuple) {
                    visitor(tuple);
                }
            }
        }
    }

    fn clear(&mut self) {
        self.input.clear();
        self.by_key.clear();
        self.members.clear();
        self.retired.clear();
        self.rows.clear();
        self.of_input.clear();
        self.child_removed.clear();
        self.child_inserted.clear();
    }

    fn initialize(&mut self, solution: &S) {
        self.clear();
        self.input.initialize(solution);
        for handle in self.input.handles() {
            self.insert_row(solution, handle, &mut |_| {});
        }
    }

    fn handles(&self) -> Vec<RowHandle> {
        self.rows.iter().map(|(h, _)| h).collect()
    }

    fn resolve<'a>(&'a self, solution: &'a S, handle: RowHandle) -> Option<Self::View<'a>> {
        let tuple = self.rows.get(handle)?.tuple;
        self.view(solution, &tuple)
    }

    fn visit_provenance(&self, handle: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        let Some(row) = self.rows.get(handle) else {
            return;
        };
        for input in &row.tuple {
            self.input.visit_provenance(*input, visitor);
        }
    }

    fn retract(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        _inserted: &mut Vec<RowHandle>,
    ) {
        removed.clear();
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
        for handle in in_removed.drain(..) {
            self.retract_row(handle, removed);
        }
        self.child_removed = in_removed;
        self.child_inserted = in_inserted;
    }

    fn insert(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        _removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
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
        for handle in in_inserted.drain(..) {
            self.insert_row(solution, handle, &mut |h| inserted.push(h));
        }
        self.child_removed = in_removed;
        self.child_inserted = in_inserted;
    }
}

impl<S, A, O, K, KE, const N: usize, F> SelfJoinNode<S, A, O, K, KE, N, F>
where
    S: Send + Sync + 'static,
    A: 'static,
    O: Operator<S>,
    for<'a> O: Operator<S, View<'a> = Leaf<'a, A>>,
    K: Eq + std::hash::Hash + Clone + Send + Sync + 'static,
    KE: KeyExtract<S, A, K> + 'static,
    F: for<'a> FilterPredicate<S, [Leaf<'a, A>; N]> + 'static,
{
    fn view<'a>(&'a self, solution: &'a S, tuple: &[RowHandle; N]) -> Option<[Leaf<'a, A>; N]> {
        let mut out = Vec::with_capacity(N);
        for handle in tuple {
            out.push(self.input.resolve(solution, *handle)?);
        }
        out.try_into().ok()
    }

    /// Removes one input row's combinations, unlinks them from their other
    /// members, and records the retracted handles.
    fn retract_row(&mut self, handle: RowHandle, removed: &mut Vec<RowHandle>) {
        let Some((key, index)) = self.members.remove(handle) else {
            return;
        };
        if let Some(mut outputs) = self.of_input.take(handle) {
            for output in outputs.drain(..) {
                let Some(row) = self.rows.retract(output) else {
                    continue;
                };
                for (at, member) in row.tuple.iter().copied().enumerate() {
                    if member == handle {
                        continue;
                    }
                    if let Some(moved) =
                        self.of_input.remove_link(member, output, row.positions[at])
                    {
                        let moved_row = self.rows.get_mut(moved).expect("moved self-join output");
                        let slot = moved_row
                            .tuple
                            .iter()
                            .position(|m| *m == member)
                            .expect("moved output keeps its member");
                        moved_row.positions[slot] = row.positions[at];
                    }
                }
                removed.push(output);
            }
            self.of_input.restore(handle, outputs);
        }
        if let std::collections::hash_map::Entry::Occupied(mut entry) = self.by_key.entry(key) {
            let bucket = entry.get_mut();
            let at = bucket.partition_point(|(i, _)| *i < index);
            debug_assert_eq!(bucket[at].1, handle);
            bucket.remove(at);
            if bucket.is_empty() {
                self.retired.push(entry.remove());
            }
        }
    }

    /// Indexes one input row and emits every combination it completes. Rows
    /// inserted earlier in the same event are already in the bucket and rows
    /// inserted later are not, so each combination is emitted exactly once; a
    /// row that is already live is a no-op.
    fn insert_row(&mut self, solution: &S, handle: RowHandle, emit: &mut impl FnMut(RowHandle)) {
        if self.members.get(handle).is_some() {
            return;
        }
        let Some(leaf) = self.input.resolve(solution, handle) else {
            return;
        };
        let index = leaf.index;
        let key = self.key.extract(solution, leaf.entity, index);
        let retired = &mut self.retired;
        let bucket = self
            .by_key
            .entry(key.clone())
            .or_insert_with(|| retired.pop().unwrap_or_default());
        let target = bucket.partition_point(|(i, _)| *i < index);
        bucket.insert(target, (index, handle));
        let mut handles = std::mem::take(&mut self.bucket_scratch);
        handles.clear();
        handles.extend(bucket.iter().map(|(_, h)| *h));
        self.members.insert(handle, (key, index));
        let rows = &mut self.rows;
        let links = &mut self.of_input;
        let input = &self.input;
        let filter = &self.filter;
        combinations_with(&handles, target, |tuple: [RowHandle; N]| {
            if !F::ACCEPTS_ALL {
                let mut views = [None; N];
                for (view, member) in views.iter_mut().zip(tuple) {
                    *view = input.resolve(solution, member);
                }
                let views = views.map(|view| view.expect("live combination member"));
                if !filter.accepts(solution, &views) {
                    return;
                }
            }
            let positions = tuple.map(|member| links.bucket(member).len());
            let output = rows.insert(SelfRow { tuple, positions });
            for member in tuple {
                links.bucket(member).push(output);
            }
            emit(output);
        });
        self.bucket_scratch = handles;
    }
}

impl<S, A, O, K, KE, const N: usize, F> ExplainOperator<S> for SelfJoinNode<S, A, O, K, KE, N, F>
where
    F: for<'a> FilterPredicate<S, [Leaf<'a, A>; N]> + 'static,
    S: Send + Sync + 'static,
    A: 'static,
    O: ExplainOperator<S>,
    for<'a> O: Operator<S, View<'a> = Leaf<'a, A>>,
    K: Eq + std::hash::Hash + Clone + Send + Sync + 'static,
    KE: KeyExtract<S, A, K> + 'static,
{
    fn explain(
        &self,
        solution: &S,
        row: &Self::View<'_>,
        origin: RowOrigin<'_, Self::Evaluation>,
        entities: &mut Vec<EntityRef>,
    ) {
        let inputs = match origin {
            RowOrigin::Retained(handle) => match self.rows.get(handle) {
                Some(row) => row.tuple.map(RowOrigin::Retained),
                None => return,
            },
            RowOrigin::Evaluation(evaluation) => [RowOrigin::Evaluation(evaluation); N],
        };
        for (leaf, input) in row.iter().zip(inputs) {
            self.input.explain(solution, leaf, input, entities);
        }
    }
}
