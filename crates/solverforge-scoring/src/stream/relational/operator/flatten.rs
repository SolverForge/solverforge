use super::Operator;
use super::{ExplainOperator, RowOrigin};
use crate::api::analysis::EntityRef;
use crate::stream::relational::{DenseRowStore, HandleMap, Leaf, RowHandle};

/// A borrowed child with its complete owning row and child position.
pub struct FlattenView<'a, V, T> {
    /// The owning input row.
    pub input: V,
    /// The borrowed child.
    pub value: &'a T,
    /// Position of the child in its owner's slice.
    pub child: usize,
}
impl<V: Copy, T> Copy for FlattenView<'_, V, T> {}
impl<V: Copy, T> Clone for FlattenView<'_, V, T> {
    fn clone(&self) -> Self {
        *self
    }
}

/// Named source of borrowed children for one input operator.
///
/// `FlattenNode` borrows children out of the solution and ties the result to the
/// solution borrow. Spelled as a raw `for<'a> Fn(&'a S, O::View<'a>) -> &'a [T]`
/// that bound cannot appear in a struct field or a return type, so a stream that
/// owns a flattened operator could not name its own type. `FlattenSource<S, O>`
/// is that bound as a name: `O` carries the borrowed view, so both an ordinary
/// closure (blanket impl) and a concrete adapter (`ParentFlatten`) satisfy it.
pub trait FlattenSource<S: 'static, O: Operator<S>> {
    /// The child item type.
    type Item: 'static;

    /// Borrows the children of one input row from the solution.
    fn flatten<'a>(&self, solution: &'a S, view: O::View<'a>) -> &'a [Self::Item];
}

/// Ordinary closures keep the current shape.
impl<S: 'static, O: Operator<S>, F, T: 'static> FlattenSource<S, O> for F
where
    F: for<'a> Fn(&'a S, O::View<'a>) -> &'a [T],
{
    type Item = T;

    #[inline]
    fn flatten<'a>(&self, solution: &'a S, view: O::View<'a>) -> &'a [T] {
        (self)(solution, view)
    }
}

/// A nameable flattened extractor: any `FlattenExtract<P>` lifted onto a
/// collection operator over `P`.
pub struct ParentFlatten<Inner> {
    inner: Inner,
}

impl<Inner> ParentFlatten<Inner> {
    /// Wraps a [`FlattenExtract`](crate::stream::FlattenExtract) extractor.
    pub fn new(inner: Inner) -> Self {
        Self { inner }
    }
}

impl<S, E, Inner, P, B> FlattenSource<S, super::CollectionNode<S, E>> for ParentFlatten<Inner>
where
    S: 'static,
    E: crate::stream::collection_extract::CollectionExtract<S, Item = P> + 'static,
    Inner: crate::stream::collection_extract::FlattenExtract<P, Item = B> + Send + Sync,
    P: 'static,
    B: 'static,
{
    type Item = B;

    #[inline]
    fn flatten<'a>(&self, _solution: &'a S, view: Leaf<'a, P>) -> &'a [B] {
        self.inner.extract(view.entity)
    }
}

struct Child {
    input: RowHandle,
    child: usize,
}
/// Flatten borrowed child slices from arbitrary input rows; retention owns only identities.
pub struct FlattenNode<O, F> {
    input: O,
    extractor: F,
    rows: DenseRowStore<Child>,
    outputs: HandleMap<Vec<RowHandle>>,
    /// Child-handle vectors retired by a retraction, kept for the next insert.
    ///
    /// A variable change retracts and re-inserts its owning row, so the same
    /// parent is rebuilt with a fresh handle on every event. Handing the retired
    /// buffer to that rebuild keeps the child handles in one allocation instead
    /// of re-growing a vector per event, which is the dominant heap traffic of a
    /// large local-search step.
    retired: Vec<Vec<RowHandle>>,
    /// Child notification scratch, reused across events.
    child_removed: Vec<RowHandle>,
    child_inserted: Vec<RowHandle>,
}
impl<O, F> FlattenNode<O, F> {
    /// Emits one row per child that `extractor` borrows from each `input` row.
    pub fn new(input: O, extractor: F) -> Self {
        Self {
            input,
            extractor,
            rows: DenseRowStore::new(),
            outputs: HandleMap::new(),
            retired: Vec::new(),
            child_removed: Vec::new(),
            child_inserted: Vec::new(),
        }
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
        F: FlattenSource<S, O>,
    {
        for input in input_removed {
            let Some(mut handles) = self.outputs.remove(*input) else {
                continue;
            };
            for &handle in &handles {
                self.rows.retract(handle);
            }
            // Exchange the first bucket with the caller's empty buffer. Later
            // buckets append in input order and keep their storage for reuse.
            if removed.is_empty() {
                std::mem::swap(removed, &mut handles);
            } else {
                removed.append(&mut handles);
            }
            self.retired.push(handles);
        }
        for input in input_inserted.iter().copied() {
            let row = self
                .input
                .resolve(solution, input)
                .expect("inserted flattened input");
            let count = self.extractor.flatten(solution, row).len();
            let mut outputs = match self.outputs.remove(input) {
                Some(mut handles) => {
                    handles.clear();
                    handles
                }
                None => self.retired.pop().unwrap_or_default(),
            };
            outputs.reserve(count);
            inserted.reserve(count);
            for child in 0..count {
                let h = self.rows.insert(Child { input, child });
                outputs.push(h);
                inserted.push(h);
            }
            self.outputs.insert(input, outputs);
        }
    }
}
impl<S: 'static, O: Operator<S>, F: FlattenSource<S, O> + 'static> Operator<S>
    for FlattenNode<O, F>
{
    type View<'a> = FlattenView<'a, O::View<'a>, F::Item>;
    type Evaluation = O::Evaluation;
    fn prepare_evaluation(&self, solution: &S) -> Self::Evaluation {
        self.input.prepare_evaluation(solution)
    }
    fn visit_evaluation<'a>(
        &'a self,
        solution: &'a S,
        evaluation: &'a Self::Evaluation,
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        self.input
            .visit_evaluation(solution, evaluation, &mut |input| {
                for (child, value) in self.extractor.flatten(solution, input).iter().enumerate() {
                    visitor(FlattenView {
                        input,
                        value,
                        child,
                    });
                }
            });
    }
    fn clear(&mut self) {
        self.input.clear();
        self.rows.clear();
        self.outputs.clear();
        self.retired.clear();
        self.child_removed.clear();
        self.child_inserted.clear();
    }
    fn initialize(&mut self, solution: &S) {
        self.clear();
        self.input.initialize(solution);
        let inserted = self.input.handles();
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
    fn resolve<'a>(&'a self, solution: &'a S, h: RowHandle) -> Option<Self::View<'a>> {
        let child = self.rows.get(h)?;
        let input = self.input.resolve(solution, child.input)?;
        let value = self.extractor.flatten(solution, input).get(child.child)?;
        Some(FlattenView {
            input,
            value,
            child: child.child,
        })
    }
    fn visit_provenance(&self, h: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        if let Some(child) = self.rows.get(h) {
            self.input.visit_provenance(child.input, visitor);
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

impl<S: 'static, O: ExplainOperator<S>, F: FlattenSource<S, O> + 'static> ExplainOperator<S>
    for FlattenNode<O, F>
{
    fn explain(
        &self,
        solution: &S,
        row: &Self::View<'_>,
        origin: RowOrigin<'_, Self::Evaluation>,
        entities: &mut Vec<EntityRef>,
    ) {
        let input = match origin {
            RowOrigin::Retained(handle) => match self.rows.get(handle) {
                Some(child) => RowOrigin::Retained(child.input),
                None => return,
            },
            RowOrigin::Evaluation(evaluation) => RowOrigin::Evaluation(evaluation),
        };
        self.input.explain(solution, &row.input, input, entities);
    }
}

#[test]
fn flattened_retraction_exchanges_buckets_with_the_caller() {
    use super::CollectionNode;
    use crate::stream::collection_extract::{source, ChangeSource};

    struct Model(Vec<Vec<usize>>);
    fn parents(model: &Model) -> &[Vec<usize>] {
        &model.0
    }
    fn children<'a>(_: &'a Model, row: Leaf<'a, Vec<usize>>) -> &'a [usize] {
        row.entity
    }
    let input = CollectionNode::new(
        source(
            parents as fn(&Model) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        0,
    );
    let mut node = FlattenNode::new(input, children);
    let values = Model(vec![vec![3, 4, 3]]);
    node.initialize(&values);
    let mut removed = Vec::with_capacity(8);
    let mut inserted = Vec::new();
    let spare = removed.as_ptr();
    let parent = node.input.handles()[0];
    let original = node.outputs.get(parent).unwrap().as_ptr();
    let expected = node.handles();
    node.retract(&values, 0, 0, &mut removed, &mut inserted);
    assert_eq!(removed, expected);
    assert_eq!(removed.as_ptr(), original);
    node.insert(&values, 0, 0, &mut removed, &mut inserted);
    let parent = node.input.handles()[0];
    let rebuilt = node.outputs.get(parent).unwrap();
    assert_eq!(rebuilt.as_ptr(), spare);
    assert_eq!(*rebuilt, inserted);
}
