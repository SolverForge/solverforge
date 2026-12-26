use super::super::{BindingId, DenseRowStore, Leaf, RowHandle};
use super::Operator;
use super::{ExplainOperator, RowOrigin};
use crate::api::analysis::EntityRef;
use crate::api::constraint_set::{EditCoupling, ListField};
use crate::stream::collection_extract::{ChangeSource, CollectionExtract};
use std::marker::PhantomData;

/// Leaf operator over one collection: one row per entity that the extractor
/// yields and accepts through `CollectionExtract::contains`.
///
/// It reacts only to notifications for the descriptor that owns its source.
pub struct CollectionNode<S, E> {
    extractor: E,
    binding: BindingId,
    rows: DenseRowStore<usize>,
    handles: Vec<Option<RowHandle>>,
    marker: PhantomData<fn() -> S>,
}

impl<S, E> CollectionNode<S, E> {
    /// Creates the node. `binding` is the authored source position reported by
    /// provenance.
    pub fn new(extractor: E, binding: u32) -> Self {
        Self {
            extractor,
            binding: BindingId(binding),
            rows: DenseRowStore::new(),
            handles: Vec::new(),
            marker: PhantomData,
        }
    }
}

impl<S: 'static, E: CollectionExtract<S> + 'static> Operator<S> for CollectionNode<S, E>
where
    E::Item: 'static,
{
    type View<'a> = Leaf<'a, E::Item>;
    type Evaluation = ();
    #[inline]
    fn prepare_evaluation(&self, _: &S) {}
    #[inline]
    fn visit_evaluation<'a>(
        &'a self,
        solution: &'a S,
        _: &'a (),
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        for (index, entity) in self.extractor.extract(solution).iter().enumerate() {
            if self.extractor.contains(solution, entity) {
                visitor(Leaf::new(entity, index));
            }
        }
    }
    fn clear(&mut self) {
        self.rows.clear();
        self.handles.clear();
    }
    #[inline(always)]
    fn initialize(&mut self, solution: &S) {
        self.rows.clear();
        self.handles.clear();
        let entities = self.extractor.extract(solution);
        self.handles.reserve(entities.len());
        for (index, entity) in entities.iter().enumerate() {
            let handle = self
                .extractor
                .contains(solution, entity)
                .then(|| self.rows.insert(index));
            self.handles.push(handle);
        }
    }
    fn handles(&self) -> Vec<RowHandle> {
        self.rows.iter().map(|(h, _)| h).collect()
    }
    fn resolve<'a>(&'a self, solution: &'a S, handle: RowHandle) -> Option<Self::View<'a>> {
        let index = *self.rows.get(handle)?;
        Some(Leaf::new(
            self.extractor.extract(solution).get(index)?,
            index,
        ))
    }
    fn edit_coupling(&self, _: &S, _: usize, _: ListField<S>) -> EditCoupling {
        match self.extractor.change_source() {
            ChangeSource::Static => EditCoupling::Unaffected,
            ChangeSource::Descriptor(_) => EditCoupling::Independent,
        }
    }
    fn rows_every_entity_of(&self, descriptor: usize) -> bool {
        self.extractor.change_source().owns_descriptor(descriptor) && self.extractor.accepts_all()
    }
    fn visit_provenance(&self, handle: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        if let Some(index) = self.rows.get(handle) {
            let descriptor = match self.extractor.change_source() {
                crate::stream::collection_extract::ChangeSource::Descriptor(d) => d,
                _ => usize::MAX,
            };
            visitor(self.binding.0, descriptor, *index);
        }
    }
    #[inline(always)]
    fn retract(
        &mut self,
        _: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        _inserted: &mut Vec<RowHandle>,
    ) {
        removed.clear();
        if !self.extractor.change_source().owns_descriptor(descriptor) {
            return;
        }
        if let Some(slot) = self.handles.get_mut(index) {
            if let Some(handle) = slot.take() {
                self.rows.retract(handle);
                removed.push(handle);
            }
        }
    }
    #[inline(always)]
    fn insert(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        _removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        inserted.clear();
        if !self.extractor.change_source().owns_descriptor(descriptor) {
            return;
        }
        if self.handles.get(index).is_some_and(Option::is_some) {
            return;
        }
        if let Some(entity) = self.extractor.extract(solution).get(index) {
            if self.extractor.contains(solution, entity) {
                let handle = self.rows.insert(index);
                self.handles.resize(self.handles.len().max(index + 1), None);
                self.handles[index] = Some(handle);
                inserted.push(handle);
            }
        }
    }
}

impl<S: 'static, E: CollectionExtract<S> + 'static> ExplainOperator<S> for CollectionNode<S, E>
where
    E::Item: std::fmt::Debug + 'static,
{
    fn explain(
        &self,
        _solution: &S,
        row: &Self::View<'_>,
        _origin: RowOrigin<'_, ()>,
        entities: &mut Vec<EntityRef>,
    ) {
        entities.push(
            EntityRef::new(row.entity).with_planning_id(self.extractor.planning_id(row.entity)),
        );
    }
}
