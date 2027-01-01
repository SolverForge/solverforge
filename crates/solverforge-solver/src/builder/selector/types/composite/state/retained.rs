//! Cartesian retention is independent of traversal. Each row owns a prefix;
//! each live pair adds one use. Only the selected root drains leaf storage.
use super::*;
use crate::heuristic::r#move::{
    composite::Nested, Move, MoveTabuSignature, SequentialCompositeMove, SequentialCompositeMoveRef,
};
use smallvec::SmallVec;
#[derive(Clone, Copy)]
pub(in super::super) enum Handle {
    Leaf(usize),
    Pair(usize),
}
pub(in super::super) struct Pair {
    pub(in super::super) left: Handle,
    pub(in super::super) right: Handle,
    pub(in super::super) entity_indices: SmallVec<[usize; 8]>,
    pub(in super::super) tabu_signature: Option<MoveTabuSignature>,
    pub(in super::super) hard: bool,
}
// Keep the large signature and metadata out of leaf slots. Both arenas
// recycle released slots without allocating a box per pair.
struct Product {
    pair: Pair,
    count: usize,
}
// Coordinates point straight into the appropriate slab. Only released slots
// join its free list: a selected slot must stay empty for sibling handles.
struct Slab<T> {
    slots: Vec<Slot<T>>,
    free: Option<usize>,
}
enum Slot<T> {
    Live { value: T, uses: usize },
    Free(Option<usize>),
    Selected,
}
impl<T> Slab<T> {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: None,
        }
    }
    fn next_slot(&self) -> usize {
        self.free.unwrap_or(self.slots.len())
    }
    fn insert(&mut self, value: T, uses: usize) -> usize {
        let slot = Slot::Live { value, uses };
        if let Some(i) = self.free {
            let Slot::Free(next) = self.slots[i] else {
                unreachable!()
            };
            self.free = next;
            self.slots[i] = slot;
            i
        } else {
            self.slots.push(slot);
            self.slots.len() - 1
        }
    }
    fn get(&self, i: usize) -> Option<&T> {
        match &self.slots[i] {
            Slot::Live { value, .. } => Some(value),
            _ => None,
        }
    }
    fn share(&mut self, i: usize) -> &T {
        let Slot::Live { value, uses } = &mut self.slots[i] else {
            unreachable!()
        };
        *uses += 1;
        value
    }
    fn release<R>(&mut self, i: usize, children: impl FnOnce(&T) -> R) -> Option<R> {
        let slot = &mut self.slots[i];
        let Slot::Live { value, uses } = slot else {
            return None;
        };
        *uses -= 1;
        if *uses != 0 {
            return None;
        }
        let result = children(value);
        *slot = Slot::Free(self.free.replace(i));
        Some(result)
    }
    fn take(&mut self, i: usize) -> T {
        let Slot::Live { value, .. } = std::mem::replace(&mut self.slots[i], Slot::Selected) else {
            unreachable!()
        };
        value
    }
}
pub(super) struct Retained<M> {
    products: Slab<Product>,
    moves: Slab<M>,
    pins: Vec<(usize, Handle)>,
    selected: bool,
}
impl<M> Retained<M> {
    pub(super) fn new() -> Self {
        Self {
            products: Slab::new(),
            moves: Slab::new(),
            pins: Vec::new(),
            selected: false,
        }
    }
}
impl<'a, S, M, Flat, FlatState, Resources>
    SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
    Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
{
    pub(in super::super) fn retain_at(
        &mut self,
        node: CompositionNodeId,
        id: CandidateId,
    ) -> Handle {
        match self.nodes[node.index()].as_mut().unwrap() {
            CursorNode::Flat => {
                let flat = node.index();
                let arena = &mut self.retained;
                let (mov, pin) = Flat::retain(
                    self.flats[flat].as_mut().unwrap(),
                    id,
                    arena.moves.next_slot(),
                );
                if let Some(i) = mov.retained_index() {
                    arena.moves.share(i);
                    return Handle::Leaf(i);
                }
                let h = Handle::Leaf(arena.moves.insert(mov, 1 + usize::from(pin)));
                if pin {
                    arena.pins.push((flat, h));
                }
                h
            }
            CursorNode::Limited { child, .. } => {
                let child = *child;
                self.retain_at(child, id)
            }
            CursorNode::Union(cursor) => {
                let (child, id) = cursor.remove(id).unwrap();
                self.retain_at(child, id)
            }
            CursorNode::Cartesian(cursor) => cursor.remove(id).expect("retained child pair"),
        }
    }
    pub(super) fn unpin(&mut self, flat: usize) {
        for i in (0..self.retained.pins.len()).rev() {
            if self.retained.pins[i].0 == flat {
                let (_, h) = self.retained.pins.swap_remove(i);
                self.release_handle(h);
            }
        }
    }
    pub(in super::super) fn pair(&mut self, mut pair: Pair) -> Handle {
        let arena = &mut self.retained;
        let mut count = match pair.left {
            Handle::Leaf(i) => {
                arena.moves.share(i);
                1
            }
            Handle::Pair(i) => {
                let child = arena.products.share(i);
                pair.hard |= child.pair.hard;
                child.count
            }
        };
        count += match pair.right {
            Handle::Leaf(_) => 1,
            Handle::Pair(i) => {
                let child = arena.products.get(i).unwrap();
                pair.hard |= child.pair.hard;
                child.count
            }
        };
        Handle::Pair(arena.products.insert(Product { pair, count }, 1))
    }
    pub(in super::super) fn entity_parts(&self, h: Handle) -> (&[usize], &[usize]) {
        match h {
            Handle::Leaf(i) => self.retained.moves.get(i).unwrap().entity_parts(),
            Handle::Pair(i) => (
                &self.retained.products.get(i).unwrap().pair.entity_indices,
                &[],
            ),
        }
    }
    #[inline]
    pub(in super::super) fn view(&self, h: Handle) -> Option<MoveCandidateRef<'_, S, M>> {
        let product = match h {
            Handle::Leaf(i) => {
                return Some(MoveCandidateRef::Borrowed(self.retained.moves.get(i)?))
            }
            Handle::Pair(i) => self.retained.products.get(i)?,
        };
        let tree = RetainedTree {
            arena: &self.retained,
            root: h,
        };
        let pair = &product.pair;
        let (first, last, name) = match (pair.left, pair.right) {
            (Handle::Leaf(l), Handle::Leaf(r)) => {
                let first = self.retained.moves.get(l)?;
                let last = self.retained.moves.get(r)?;
                let name = first.variable_name();
                (
                    first,
                    last,
                    if name == last.variable_name() {
                        name
                    } else {
                        "cartesian_product"
                    },
                )
            }
            _ => tree.endpoints::<S>()?,
        };
        let view = SequentialCompositeMoveRef::from_parts(
            first,
            last,
            first.descriptor_index(),
            &pair.entity_indices,
            name,
            pair.tabu_signature.as_ref(),
            pair.hard,
        );
        Some(MoveCandidateRef::Sequential(if product.count == 2 {
            view
        } else {
            view.with_nested(Nested::new(tree))
        }))
    }
    pub(in super::super) fn release_handle(&mut self, h: Handle) {
        match h {
            Handle::Leaf(i) => {
                self.retained.moves.release(i, |_| ());
            }
            Handle::Pair(i) => {
                if let Some((left, right)) = self
                    .retained
                    .products
                    .release(i, |p| (p.pair.left, p.pair.right))
                {
                    self.release_handle(left);
                    self.release_handle(right);
                }
            }
        }
    }
    fn own(&mut self, h: Handle) -> M {
        match h {
            Handle::Leaf(i) => self.retained.moves.take(i),
            Handle::Pair(i) => {
                let p = self.retained.products.take(i).pair;
                let left = self.own(p.left);
                let right = self.own(p.right);
                let descriptor = left.descriptor_index();
                M::from_sequential(
                    SequentialCompositeMove::new(
                        left,
                        right,
                        descriptor,
                        p.entity_indices,
                        p.tabu_signature,
                    )
                    .with_require_hard_improvement(p.hard),
                )
            }
        }
    }
    fn commit<D: Director<S>>(&mut self, h: Handle, d: &mut D) {
        match h {
            Handle::Leaf(i) => self.retained.moves.take(i).apply_owned(d),
            Handle::Pair(i) => {
                let p = self.retained.products.take(i).pair;
                self.commit(p.left, d);
                self.commit(p.right, d);
            }
        }
    }
    pub(super) fn take_at(&mut self, node_id: CompositionNodeId, id: CandidateId) -> M {
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            return cursor.take_candidate(id);
        }
        let mut node = self.nodes[node_id.index()]
            .take()
            .expect("composition cursor must be open");
        let result = match &mut node {
            CursorNode::Flat => unreachable!("flat cursors are taken from in place"),
            CursorNode::Limited { child, .. } => self.take_at(*child, id),
            CursorNode::Union(cursor) => {
                let (child, id) = cursor
                    .remove(id)
                    .expect("selected union candidate must exist");
                self.take_at(child, id)
            }
            CursorNode::Cartesian(cursor) => {
                self.retained.selected = true;
                self.own(cursor.remove(id).expect("selected pair"))
            }
        };
        self.nodes[node_id.index()] = Some(node);
        result
    }

    pub(in super::super) fn release_at(
        &mut self,
        node_id: CompositionNodeId,
        id: CandidateId,
    ) -> bool {
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            return cursor.release_candidate(id);
        }
        match self.nodes[node_id.index()]
            .as_mut()
            .expect("composition cursor must be open")
        {
            CursorNode::Flat => unreachable!("flat cursors release in place"),
            CursorNode::Limited { child, .. } => {
                let child = *child;
                self.release_at(child, id)
            }
            CursorNode::Union(cursor) => cursor
                .remove(id)
                .is_some_and(|(child, id)| self.release_at(child, id)),
            CursorNode::Cartesian(cursor) => cursor.remove(id).is_some_and(|h| {
                // Selection drains shared leaves. A stale sibling still owns
                // its other children, but its candidate ID is no longer live.
                let live = !self.retained.selected || self.view(h).is_some();
                self.release_handle(h);
                live
            }),
        }
    }

    pub(super) fn apply_at<D: Director<S>>(
        &mut self,
        node_id: CompositionNodeId,
        id: CandidateId,
        director: &mut D,
    ) {
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            cursor.apply_owned_candidate(id, director);
            return;
        }
        let mut node = self.nodes[node_id.index()]
            .take()
            .expect("composition cursor must be open");
        match &mut node {
            CursorNode::Flat => unreachable!("flat cursors apply in place"),
            CursorNode::Limited { child, .. } => self.apply_at(*child, id, director),
            CursorNode::Union(cursor) => {
                let (child, id) = cursor
                    .remove(id)
                    .expect("selected union candidate must exist");
                self.apply_at(child, id, director);
            }
            CursorNode::Cartesian(cursor) => {
                self.retained.selected = true;
                self.commit(cursor.remove(id).expect("selected pair"), director)
            }
        }
        self.nodes[node_id.index()] = Some(node);
    }
}
/// A cursor borrow keeps the arena stable throughout a nested trial.
pub(crate) struct RetainedTree<'a, M> {
    arena: &'a Retained<M>,
    root: Handle,
}
impl<'a, M> RetainedTree<'a, M> {
    fn endpoints<S: PlanningSolution>(&self) -> Option<(&'a M, &'a M, &'a str)>
    where
        M: Move<S>,
    {
        let mut first = None;
        let mut last = None;
        let mut name = "";
        // A selected sibling may have drained a leaf anywhere in this tree.
        self.visit(&mut |m| {
            if first.is_none() {
                first = Some(m);
                name = m.variable_name();
            } else if name != m.variable_name() {
                name = "cartesian_product";
            }
            last = Some(m);
            Some(())
        })?;
        Some((first?, last?, name))
    }
    fn children(&self, index: usize) -> Option<[Self; 2]> {
        let pair = &self.arena.products.get(index)?.pair;
        Some([pair.left, pair.right].map(|root| Self {
            arena: self.arena,
            root,
        }))
    }
    pub(crate) fn side(&self, i: usize) -> Self {
        let Handle::Pair(index) = self.root else {
            unreachable!()
        };
        let [left, right] = self.children(index).unwrap();
        if i == 0 {
            left
        } else {
            right
        }
    }
    pub(crate) fn count(&self) -> usize {
        match self.root {
            Handle::Leaf(_) => 1,
            Handle::Pair(i) => self.arena.products.get(i).unwrap().count,
        }
    }
    pub(crate) fn visit(&self, f: &mut impl FnMut(&'a M) -> Option<()>) -> Option<()> {
        match self.root {
            Handle::Leaf(i) => f(self.arena.moves.get(i)?),
            Handle::Pair(i) => {
                let [left, right] = self.children(i)?;
                left.visit(f)?;
                right.visit(f)
            }
        }
    }
    pub(crate) fn reverse_prefix(&self, len: usize, f: &mut impl FnMut(&'a M)) {
        if len == 0 {
            return;
        }
        match self.root {
            Handle::Leaf(i) => f(self.arena.moves.get(i).unwrap()),
            Handle::Pair(i) => {
                let [left, right] = self.children(i).unwrap();
                let split = left.count();
                if len > split {
                    right.reverse_prefix(len - split, f);
                }
                left.reverse_prefix(len.min(split), f);
            }
        }
    }
    pub(crate) fn identity<S: PlanningSolution>(
        &self,
    ) -> Option<crate::stats::CandidateTraceIdentity>
    where
        M: Move<S>,
    {
        match self.root {
            Handle::Leaf(i) => self.arena.moves.get(i)?.candidate_trace_identity(),
            Handle::Pair(i) => {
                let [left, right] = self.children(i)?;
                Some(crate::stats::CandidateTraceIdentity::composite(
                    "sequential_composite",
                    [left.identity::<S>()?, right.identity::<S>()?],
                ))
            }
        }
    }
}
