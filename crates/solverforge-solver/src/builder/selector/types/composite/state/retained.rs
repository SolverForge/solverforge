//! Cartesian retention is independent of traversal. Each row owns a prefix;
//! each live pair adds one use. Only the selected root drains leaf storage.
use super::*;
use crate::heuristic::r#move::{
    composite::Nested, MoveTabuSignature, SequentialCompositeMove, SequentialCompositeMoveRef,
};
use smallvec::SmallVec;
#[derive(Clone, Copy)]
pub(in super::super) struct Handle(pub(super) usize);
pub(in super::super) struct Pair {
    pub(in super::super) left: Handle,
    pub(in super::super) right: Handle,
    pub(in super::super) entity_indices: SmallVec<[usize; 8]>,
    pub(in super::super) tabu_signature: Option<MoveTabuSignature>,
    pub(in super::super) hard: bool,
}
// Keep the large signature and sequence out of leaf slots. Both arenas
// recycle released slots without allocating a box per pair.
struct Product {
    pair: Pair,
    leaves: SmallVec<[(usize, usize); 4]>,
    split: usize,
}
enum Node {
    Leaf(usize),
    Pair(usize),
}
struct Entry {
    uses: usize,
    node: Node,
}
pub(super) struct Retained<M> {
    entries: Vec<Option<Entry>>,
    products: Vec<Option<Product>>,
    spare: Vec<usize>,
    moves: Vec<Option<M>>,
    free: Vec<usize>,
    vacant: Vec<usize>,
    pins: Vec<(usize, Handle)>,
    selected: bool,
}
impl<M> Retained<M> {
    pub(super) fn new() -> Self {
        Self {
            entries: Vec::new(),
            products: Vec::new(),
            spare: Vec::new(),
            moves: Vec::new(),
            free: Vec::new(),
            vacant: Vec::new(),
            pins: Vec::new(),
            selected: false,
        }
    }
    fn product(&mut self, product: Product) -> Handle {
        let i = if let Some(i) = self.spare.pop() {
            self.products[i] = Some(product);
            i
        } else {
            self.products.push(Some(product));
            self.products.len() - 1
        };
        self.add(Node::Pair(i))
    }
    fn remove_product(&mut self, i: usize) -> Pair {
        self.spare.push(i);
        self.products[i].take().unwrap().pair
    }
    fn next_slot(&self) -> usize {
        self.vacant.last().copied().unwrap_or(self.entries.len())
    }
    fn add(&mut self, node: Node) -> Handle {
        let entry = Some(Entry { node, uses: 1 });
        if let Some(i) = self.vacant.pop() {
            self.entries[i] = entry;
            Handle(i)
        } else {
            self.entries.push(entry);
            Handle(self.entries.len() - 1)
        }
    }
    // Only released entries can be reused. Selected prefixes can still have
    // siblings pointing to them; a consumed coordinate must stay empty.
    fn take(&mut self, i: usize) -> M {
        self.moves[i].take().unwrap()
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
                let (mov, pin) =
                    Flat::retain(self.flats[flat].as_mut().unwrap(), id, arena.next_slot());
                if let Some(i) = mov.retained_index() {
                    arena.entries[i].as_mut().unwrap().uses += 1;
                    return Handle(i);
                }
                let slot = if let Some(i) = arena.free.pop() {
                    arena.moves[i] = Some(mov);
                    i
                } else {
                    arena.moves.push(Some(mov));
                    arena.moves.len() - 1
                };
                let h = arena.add(Node::Leaf(slot));
                if pin {
                    arena.entries[h.0].as_mut().unwrap().uses += 1;
                    arena.pins.push((flat, h));
                }
                h
            }
            CursorNode::Limited { child, .. } => {
                let child = *child;
                self.retain_at(child, id)
            }
            CursorNode::Union(cursor) => {
                let (child, id) = cursor.coordinate(id).unwrap();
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
    fn append(&self, h: Handle, leaves: &mut SmallVec<[(usize, usize); 4]>) -> bool {
        match self.node(h).unwrap() {
            Node::Leaf(i) => {
                leaves.push((*i, 0));
                false
            }
            Node::Pair(i) => {
                let child = self.retained.products[*i].as_ref().unwrap();
                leaves.extend_from_slice(&child.leaves);
                child.pair.hard
            }
        }
    }
    pub(in super::super) fn pair(&mut self, mut pair: Pair) -> Handle {
        let mut leaves = SmallVec::new();
        pair.hard |= self.append(pair.left, &mut leaves);
        let split = leaves.len();
        pair.hard |= self.append(pair.right, &mut leaves);
        leaves.last_mut().unwrap().1 += 1;
        self.retained.entries[pair.left.0].as_mut().unwrap().uses += 1;
        self.retained.product(Product {
            pair,
            leaves,
            split,
        })
    }
    fn node(&self, h: Handle) -> Option<&Node> {
        Some(&self.retained.entries[h.0].as_ref()?.node)
    }
    pub(in super::super) fn entities(&self, h: Handle) -> &[usize] {
        match self.node(h).unwrap() {
            Node::Leaf(i) => self.retained.moves[*i].as_ref().unwrap().entity_indices(),
            Node::Pair(i) => {
                &self.retained.products[*i]
                    .as_ref()
                    .unwrap()
                    .pair
                    .entity_indices
            }
        }
    }
    pub(in super::super) fn view(&self, h: Handle) -> Option<MoveCandidateRef<'_, S, M>> {
        let moves = &self.retained.moves;
        let (pair, leaves, split) = match self.node(h)? {
            Node::Leaf(i) => return Some(MoveCandidateRef::Borrowed(moves[*i].as_ref()?)),
            Node::Pair(i) => {
                let p = self.retained.products[*i].as_ref()?;
                (&p.pair, &p.leaves, p.split)
            }
        };
        self.node(pair.left)?;
        self.node(pair.right)?;
        let first = moves[leaves[0].0].as_ref()?;
        let last = moves[leaves.last()?.0].as_ref()?;
        let mut name = first.variable_name();
        for &(i, _) in &leaves[1..] {
            if moves[i].as_ref()?.variable_name() != name {
                name = "cartesian_product";
            }
        }

        let view = SequentialCompositeMoveRef::from_parts(
            first,
            last,
            first.descriptor_index(),
            &pair.entity_indices,
            name,
            pair.tabu_signature.as_ref(),
            pair.hard,
        );
        Some(MoveCandidateRef::Sequential(if leaves.len() == 2 {
            view
        } else {
            view.with_nested(Nested::new(moves, leaves, split))
        }))
    }
    pub(in super::super) fn release_handle(&mut self, h: Handle) {
        let slot = &mut self.retained.entries[h.0];
        let Some(entry) = slot else { return };
        entry.uses -= 1;
        if entry.uses > 0 {
            return;
        }
        self.retained.vacant.push(h.0);
        match slot.take().unwrap().node {
            Node::Leaf(i) => {
                self.retained.free.push(i);
                drop(self.retained.take(i));
            }
            Node::Pair(i) => {
                let p = self.retained.remove_product(i);
                self.release_handle(p.left);
                self.release_handle(p.right);
            }
        }
    }
    fn own(&mut self, h: Handle) -> M {
        match self.retained.entries[h.0].take().unwrap().node {
            Node::Leaf(i) => self.retained.take(i),
            Node::Pair(i) => {
                let p = self.retained.remove_product(i);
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
        match self.retained.entries[h.0].take().unwrap().node {
            Node::Leaf(i) => self.retained.take(i).apply_owned(d),
            Node::Pair(i) => {
                let p = self.retained.remove_product(i);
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
                    .coordinate(id)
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
        let mut node = self.nodes[node_id.index()]
            .take()
            .expect("composition cursor must be open");
        let result = match &mut node {
            CursorNode::Flat => unreachable!("flat cursors release in place"),
            CursorNode::Limited { child, .. } => self.release_at(*child, id),
            CursorNode::Union(cursor) => cursor
                .coordinate(id)
                .is_some_and(|(child, id)| self.release_at(child, id)),
            CursorNode::Cartesian(cursor) => cursor.remove(id).is_some_and(|h| {
                // Selection drains shared leaves. A stale sibling still owns
                // its other children, but its candidate ID is no longer live.
                let live = !self.retained.selected || self.view(h).is_some();
                self.release_handle(h);
                live
            }),
        };
        self.nodes[node_id.index()] = Some(node);
        result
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
                    .coordinate(id)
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
