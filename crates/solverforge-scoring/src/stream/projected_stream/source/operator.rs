use std::marker::PhantomData;

#[cfg(test)]
mod tests;

use crate::api::analysis::EntityRef;
use crate::stream::{
    collector::{Accumulator, Collector},
    relational::{
        hash::FastMap,
        operator::{ExplainOperator, Operator, RowOrigin},
        DenseRowStore, RowHandle,
    },
};

use super::{ExplainSource, RowCoordinate, RowOwner, Source};

#[doc(hidden)]
pub struct ProjectedRow<'a, Out> {
    pub(crate) value: &'a Out,
}

impl<Out> Copy for ProjectedRow<'_, Out> {}
impl<Out> Clone for ProjectedRow<'_, Out> {
    fn clone(&self) -> Self {
        *self
    }
}

struct StoredRow<Out> {
    coordinate: RowCoordinate,
    value: Out,
}

#[doc(hidden)]
pub struct SourceNode<S, Out, Src>
where
    Src: Source<S, Out>,
{
    source: Src,
    source_state: Option<Src::State>,
    rows: DenseRowStore<StoredRow<Out>>,
    by_coordinate: FastMap<RowCoordinate, RowHandle>,
    by_owner: FastMap<RowOwner, Vec<RowHandle>>,
    pending: Vec<(RowCoordinate, Out)>,
    marker: PhantomData<fn() -> S>,
}

impl<S, Out, Src> SourceNode<S, Out, Src>
where
    Src: Source<S, Out>,
{
    pub(crate) fn new(source: Src) -> Self {
        Self {
            source,
            source_state: None,
            rows: DenseRowStore::new(),
            by_coordinate: FastMap::default(),
            by_owner: FastMap::default(),
            pending: Vec::new(),
            marker: PhantomData,
        }
    }

    fn insert_row(&mut self, coordinate: RowCoordinate, value: Out) -> Option<RowHandle> {
        if self.by_coordinate.contains_key(&coordinate) {
            return None;
        }
        let handle = self.rows.insert(StoredRow { coordinate, value });
        self.by_coordinate.insert(coordinate, handle);
        coordinate.for_each_owner(|owner| {
            self.by_owner
                .entry(owner)
                .or_insert_with(|| Vec::with_capacity(Src::MAX_EMITS))
                .push(handle);
        });
        Some(handle)
    }

    fn remove_handle(&mut self, handle: RowHandle, detached: RowOwner) {
        let row = self
            .rows
            .retract(handle)
            .expect("live projected owner handle");
        self.by_coordinate.remove(&row.coordinate);
        row.coordinate.for_each_owner(|owner| {
            if owner == detached {
                return;
            }
            let remove_bucket = if let Some(handles) = self.by_owner.get_mut(&owner) {
                handles.retain(|candidate| *candidate != handle);
                handles.is_empty()
            } else {
                false
            };
            if remove_bucket {
                self.by_owner.remove(&owner);
            }
        });
    }

    fn localized_owners(
        &self,
        descriptor: usize,
        index: usize,
    ) -> smallvec::SmallVec<[RowOwner; 2]> {
        (0..self.source.source_count())
            .filter(|slot| self.source.change_source(*slot).owns_descriptor(descriptor))
            .map(|source_slot| RowOwner {
                source_slot,
                entity_index: index,
            })
            .collect()
    }
}

impl<S, Out, Src> Operator<S> for SourceNode<S, Out, Src>
where
    S: Send + Sync + 'static,
    Out: Send + Sync + 'static,
    Src: Source<S, Out> + 'static,
{
    type View<'a> = ProjectedRow<'a, Out>;
    type Evaluation = (Src::State, Vec<(RowCoordinate, Out)>);

    fn prepare_evaluation(&self, solution: &S) -> Self::Evaluation {
        let state = self.source.build_state(solution);
        let mut rows = Vec::new();
        self.source
            .collect_all(solution, &state, |coordinate, value| {
                rows.push((coordinate, value))
            });
        (state, rows)
    }

    fn visit_evaluation<'a>(
        &'a self,
        _solution: &'a S,
        evaluation: &'a Self::Evaluation,
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        for (coordinate, value) in &evaluation.1 {
            let _ = coordinate;
            visitor(ProjectedRow { value });
        }
    }

    fn clear(&mut self) {
        self.source_state = None;
        self.rows.clear();
        self.by_coordinate.clear();
        self.by_owner.clear();
        self.pending.clear();
    }

    fn initialize(&mut self, solution: &S) {
        self.clear();
        let state = self.source.build_state(solution);
        let mut rows = Vec::new();
        self.source
            .collect_all(solution, &state, |coordinate, value| {
                rows.push((coordinate, value))
            });
        self.source_state = Some(state);
        for (coordinate, value) in rows {
            self.insert_row(coordinate, value);
        }
    }

    fn handles(&self) -> Vec<RowHandle> {
        self.rows.iter().map(|(handle, _)| handle).collect()
    }

    fn resolve<'a>(&'a self, _solution: &'a S, handle: RowHandle) -> Option<Self::View<'a>> {
        self.rows
            .get(handle)
            .map(|row| ProjectedRow { value: &row.value })
    }

    fn visit_provenance(&self, handle: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        let Some(row) = self.rows.get(handle) else {
            return;
        };
        row.coordinate.for_each_owner(|owner| {
            if let crate::stream::collection_extract::ChangeSource::Descriptor(descriptor) =
                self.source.change_source(owner.source_slot)
            {
                visitor(owner.source_slot as u32, descriptor, owner.entity_index);
            }
        });
    }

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
        let owners = self.localized_owners(descriptor, index);
        // Detach before retiring rows: never rescan the shrinking owner bucket.
        // Removing a shared row also unlinks it from later owners, so each
        // handle reaches the output once, in source and emission order.
        for &owner in &owners {
            let Some(handles) = self.by_owner.remove(&owner) else {
                continue;
            };
            for &handle in &handles {
                self.remove_handle(handle, owner);
            }
            if removed.is_empty() && handles.capacity() >= removed.capacity() {
                *removed = handles;
            } else {
                removed.extend(handles);
            }
        }
        if let Some(state) = self.source_state.as_mut() {
            for owner in owners {
                self.source.retract_entity_state(
                    solution,
                    state,
                    owner.source_slot,
                    owner.entity_index,
                );
            }
        }
    }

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
        let owners = self.localized_owners(descriptor, index);
        if owners.is_empty() {
            return;
        }
        if self.source_state.is_none() {
            self.source_state = Some(self.source.build_state(solution));
        }
        let state = self.source_state.as_mut().expect("projected source state");
        for owner in &owners {
            self.source
                .insert_entity_state(solution, state, owner.source_slot, owner.entity_index);
        }
        let state = self.source_state.as_ref().expect("projected source state");
        let mut rows = std::mem::take(&mut self.pending);
        for owner in owners {
            self.source.collect_entity(
                solution,
                state,
                owner.source_slot,
                owner.entity_index,
                |coordinate, value| rows.push((coordinate, value)),
            );
        }
        for (coordinate, value) in rows.drain(..) {
            if let Some(handle) = self.insert_row(coordinate, value) {
                inserted.push(handle);
            }
        }
        self.pending = rows;
    }
}

#[doc(hidden)]
pub struct ProjectedCollector<C, V, R, Acc> {
    inner: C,
    marker: PhantomData<fn() -> (V, R, Acc)>,
}

impl<C, V, R, Acc> ProjectedCollector<C, V, R, Acc> {
    pub(crate) fn new(inner: C) -> Self {
        Self {
            inner,
            marker: PhantomData,
        }
    }
}

impl<Out, C, V, R, Acc> Collector<ProjectedRow<'_, Out>> for ProjectedCollector<C, V, R, Acc>
where
    C: for<'a> Collector<&'a Out, Value = V, Result = R, Accumulator = Acc>,
    Acc: Accumulator<V, R>,
    R: Send + Sync,
{
    type Value = V;
    type Result = R;
    type Accumulator = Acc;
    fn extract(&self, input: ProjectedRow<'_, Out>) -> V {
        self.inner.extract(input.value)
    }
    fn create_accumulator(&self) -> Acc {
        self.inner.create_accumulator()
    }
}

/// A projected row is explained by the entities it was projected from: its
/// coordinate's owners, read from the source.
impl<S, Out, Src> ExplainOperator<S> for SourceNode<S, Out, Src>
where
    S: Send + Sync + 'static,
    Out: Send + Sync + 'static,
    Src: ExplainSource<S, Out> + 'static,
{
    fn explain(
        &self,
        solution: &S,
        row: &Self::View<'_>,
        origin: RowOrigin<'_, Self::Evaluation>,
        entities: &mut Vec<EntityRef>,
    ) {
        let coordinate = match origin {
            RowOrigin::Retained(handle) => self.rows.get(handle).map(|stored| stored.coordinate),
            RowOrigin::Evaluation((_, rows)) => evaluated_coordinate(rows, row.value),
        };
        if let Some(coordinate) = coordinate {
            coordinate.for_each_owner(|owner| self.source.explain_owner(solution, owner, entities));
        }
    }
}

/// The coordinate of the evaluated row whose value `value` borrows. The
/// value lives in `rows`, so its offset from the first row's value gives its
/// position directly; the address check rejects a value from anywhere else.
fn evaluated_coordinate<Out>(rows: &[(RowCoordinate, Out)], value: &Out) -> Option<RowCoordinate> {
    let first = &rows.first()?.1;
    let stride = std::mem::size_of::<(RowCoordinate, Out)>();
    let offset = (value as *const Out as usize).checked_sub(first as *const Out as usize)?;
    let (coordinate, candidate) = rows.get(offset / stride)?;
    std::ptr::eq(candidate, value).then_some(*coordinate)
}
