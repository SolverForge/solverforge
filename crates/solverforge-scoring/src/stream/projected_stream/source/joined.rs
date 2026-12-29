use std::hash::Hash;
use std::marker::PhantomData;

use crate::stream::collection_extract::{ChangeSource, CollectionExtract};
use crate::stream::filter::BiFilter;
use crate::stream::relational::{DenseRowStore, HashIndex, RowHandle};

use super::{ExplainSource, RowCoordinate, RowOwner, Source};
use crate::api::analysis::EntityRef;

/// Projected source over a keyed cross join: each accepted `(A, B)` pair with
/// equal keys emits one `Out` row. Built by `stream::cross::Bi::project`.
pub struct JoinedSource<S, A, B, K, EA, EB, KA, KB, F, P, Out> {
    extractor_a: EA,
    extractor_b: EB,
    key_a: KA,
    key_b: KB,
    filter: F,
    project: P,
    _phantom: PhantomData<(fn() -> S, fn() -> A, fn() -> B, fn() -> K, fn() -> Out)>,
}

impl<S, A, B, K, EA, EB, KA, KB, F, P, Out> JoinedSource<S, A, B, K, EA, EB, KA, KB, F, P, Out> {
    pub(crate) fn new(
        extractor_a: EA,
        extractor_b: EB,
        key_a: KA,
        key_b: KB,
        filter: F,
        project: P,
    ) -> Self {
        Self {
            extractor_a,
            extractor_b,
            key_a,
            key_b,
            filter,
            project,
            _phantom: PhantomData,
        }
    }
}

/// Retained join index state. Each source position owns at most one live handle.
pub struct JoinedState<K> {
    left: JoinedSide<K>,
    right: JoinedSide<K>,
}

struct JoinedSide<K> {
    by_key: HashIndex<K>,
    rows: DenseRowStore<usize>,
    handles: Vec<Option<RowHandle>>,
}

impl<K: Eq + Hash> Default for JoinedState<K> {
    fn default() -> Self {
        Self {
            left: JoinedSide::new(),
            right: JoinedSide::new(),
        }
    }
}

impl<K: Eq + Hash> JoinedSide<K> {
    fn new() -> Self {
        Self {
            by_key: HashIndex::new(),
            rows: DenseRowStore::new(),
            handles: Vec::new(),
        }
    }

    fn insert(&mut self, index: usize, key: K) {
        if self.handles.len() <= index {
            self.handles.resize(index + 1, None);
        }
        let handle = *self.handles[index].get_or_insert_with(|| self.rows.insert(index));
        self.by_key.insert(handle, key);
    }

    fn retract(&mut self, index: usize) {
        if let Some(handle) = self.handles.get_mut(index).and_then(Option::take) {
            self.by_key.remove(handle);
            self.rows.retract(handle);
        }
    }

    fn indexes(&self, key: &K) -> impl Iterator<Item = usize> + '_ {
        self.by_key
            .lookup(key)
            .iter()
            .filter_map(|h| self.rows.get(*h).copied())
    }
}

impl<S, A, B, K, EA, EB, KA, KB, F, P, Out> Source<S, Out>
    for JoinedSource<S, A, B, K, EA, EB, KA, KB, F, P, Out>
where
    S: Send + Sync + 'static,
    A: Send + Sync + 'static,
    B: Send + Sync + 'static,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    EA: CollectionExtract<S, Item = A>,
    EB: CollectionExtract<S, Item = B>,
    KA: Fn(&A) -> K + Send + Sync,
    KB: Fn(&B) -> K + Send + Sync,
    F: BiFilter<S, A, B>,
    P: Fn(&A, &B) -> Out + Send + Sync,
    Out: Send + Sync + 'static,
{
    type State = JoinedState<K>;

    const MAX_EMITS: usize = 1;

    fn source_count(&self) -> usize {
        2
    }

    fn change_source(&self, slot: usize) -> ChangeSource {
        match slot {
            0 => self.extractor_a.change_source(),
            1 => self.extractor_b.change_source(),
            _ => ChangeSource::Static,
        }
    }

    fn build_state(&self, solution: &S) -> Self::State {
        let mut state = JoinedState::default();
        for (idx, entity) in self.extractor_a.extract(solution).iter().enumerate() {
            if !self.extractor_a.contains(solution, entity) {
                continue;
            }
            state.left.insert(idx, (self.key_a)(entity));
        }
        for (idx, entity) in self.extractor_b.extract(solution).iter().enumerate() {
            if !self.extractor_b.contains(solution, entity) {
                continue;
            }
            state.right.insert(idx, (self.key_b)(entity));
        }
        state
    }

    fn collect_all<V>(&self, solution: &S, state: &Self::State, mut visit: V)
    where
        V: FnMut(RowCoordinate, Out),
    {
        let entities_a = self.extractor_a.extract(solution);
        let entities_b = self.extractor_b.extract(solution);
        for (a_idx, entity) in entities_a.iter().enumerate() {
            if !self.extractor_a.contains(solution, entity) {
                continue;
            }
            let key = (self.key_a)(entity);
            for b_idx in state.right.indexes(&key) {
                self.project_pair(solution, entities_a, entities_b, a_idx, b_idx, &mut visit);
            }
        }
    }

    fn collect_entity<V>(
        &self,
        solution: &S,
        state: &Self::State,
        slot: usize,
        entity_index: usize,
        mut visit: V,
    ) where
        V: FnMut(RowCoordinate, Out),
    {
        let entities_a = self.extractor_a.extract(solution);
        let entities_b = self.extractor_b.extract(solution);
        match slot {
            0 => {
                let Some(entity) = entities_a.get(entity_index) else {
                    return;
                };
                if !self.extractor_a.contains(solution, entity) {
                    return;
                }
                let key = (self.key_a)(entity);
                for b_idx in state.right.indexes(&key) {
                    self.project_pair(
                        solution,
                        entities_a,
                        entities_b,
                        entity_index,
                        b_idx,
                        &mut visit,
                    );
                }
            }
            1 => {
                let Some(entity) = entities_b.get(entity_index) else {
                    return;
                };
                if !self.extractor_b.contains(solution, entity) {
                    return;
                }
                let key = (self.key_b)(entity);
                for a_idx in state.left.indexes(&key) {
                    self.project_pair(
                        solution,
                        entities_a,
                        entities_b,
                        a_idx,
                        entity_index,
                        &mut visit,
                    );
                }
            }
            _ => {}
        }
    }

    fn insert_entity_state(
        &self,
        solution: &S,
        state: &mut Self::State,
        slot: usize,
        entity_index: usize,
    ) {
        match slot {
            0 => {
                if let Some(entity) = self.extractor_a.extract(solution).get(entity_index) {
                    if !self.extractor_a.contains(solution, entity) {
                        return;
                    }
                    state.left.insert(entity_index, (self.key_a)(entity));
                }
            }
            1 => {
                if let Some(entity) = self.extractor_b.extract(solution).get(entity_index) {
                    if !self.extractor_b.contains(solution, entity) {
                        return;
                    }
                    state.right.insert(entity_index, (self.key_b)(entity));
                }
            }
            _ => {}
        }
    }

    fn retract_entity_state(
        &self,
        solution: &S,
        state: &mut Self::State,
        slot: usize,
        entity_index: usize,
    ) {
        // Preserve extractor and key callback order. The retained handle,
        // not a potentially changed key, identifies the old membership.
        match slot {
            0 => {
                if let Some(entity) = self.extractor_a.extract(solution).get(entity_index) {
                    let _ = (self.key_a)(entity);
                    state.left.retract(entity_index);
                }
            }
            1 => {
                if let Some(entity) = self.extractor_b.extract(solution).get(entity_index) {
                    let _ = (self.key_b)(entity);
                    state.right.retract(entity_index);
                }
            }
            _ => {}
        }
    }
}

impl<S, A, B, K, EA, EB, KA, KB, F, P, Out> JoinedSource<S, A, B, K, EA, EB, KA, KB, F, P, Out>
where
    EA: CollectionExtract<S, Item = A>,
    EB: CollectionExtract<S, Item = B>,
    F: BiFilter<S, A, B>,
    P: Fn(&A, &B) -> Out + Send + Sync,
{
    fn project_pair<V>(
        &self,
        solution: &S,
        entities_a: &[A],
        entities_b: &[B],
        a_idx: usize,
        b_idx: usize,
        visit: &mut V,
    ) where
        V: FnMut(RowCoordinate, Out),
    {
        let Some(a) = entities_a.get(a_idx) else {
            return;
        };
        let Some(b) = entities_b.get(b_idx) else {
            return;
        };
        if !self.extractor_a.contains(solution, a) || !self.extractor_b.contains(solution, b) {
            return;
        }
        if !self.filter.test(solution, a, b, a_idx, b_idx) {
            return;
        }
        let coordinate = RowCoordinate::pair(0, a_idx, 1, b_idx, 0);
        visit(coordinate, (self.project)(a, b));
    }
}

impl<S, A, B, K, EA, EB, KA, KB, F, P, Out> ExplainSource<S, Out>
    for JoinedSource<S, A, B, K, EA, EB, KA, KB, F, P, Out>
where
    S: Send + Sync + 'static,
    A: std::fmt::Debug + Send + Sync + 'static,
    B: std::fmt::Debug + Send + Sync + 'static,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    EA: CollectionExtract<S, Item = A>,
    EB: CollectionExtract<S, Item = B>,
    KA: Fn(&A) -> K + Send + Sync,
    KB: Fn(&B) -> K + Send + Sync,
    F: BiFilter<S, A, B>,
    P: Fn(&A, &B) -> Out + Send + Sync,
    Out: Send + Sync + 'static,
{
    fn explain_owner(&self, solution: &S, owner: RowOwner, entities: &mut Vec<EntityRef>) {
        match owner.source_slot {
            0 => {
                if let Some(entity) = self.extractor_a.extract(solution).get(owner.entity_index) {
                    entities.push(
                        EntityRef::new(entity)
                            .with_planning_id(self.extractor_a.planning_id(entity)),
                    );
                }
            }
            1 => {
                if let Some(entity) = self.extractor_b.extract(solution).get(owner.entity_index) {
                    entities.push(
                        EntityRef::new(entity)
                            .with_planning_id(self.extractor_b.planning_id(entity)),
                    );
                }
            }
            _ => {}
        }
    }
}
