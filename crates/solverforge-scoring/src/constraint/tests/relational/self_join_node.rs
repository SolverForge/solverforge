// SelfJoinNode: unique ordered index combinations within one collection.
use crate::stream::collection_extract::{source, ChangeSource};
use crate::stream::relational::operator::{CollectionNode, Operator, SelfJoinNode};
use crate::stream::relational::Leaf;

#[derive(Clone, Debug)]
struct Item {
    key: u32,
}

#[derive(Clone)]
struct Model {
    items: Vec<Item>,
}

fn items(m: &Model) -> &[Item] {
    m.items.as_slice()
}

type Source = crate::stream::collection_extract::SourceExtract<fn(&Model) -> &[Item]>;
type Node = SelfJoinNode<
    Model,
    Item,
    CollectionNode<Model, Source>,
    u32,
    fn(&Model, &Item, usize) -> u32,
    2,
>;

fn node() -> Node {
    let input = CollectionNode::new(
        source(items as fn(&Model) -> &[Item], ChangeSource::Descriptor(0)),
        0,
    );
    let key = (|_s: &Model, i: &Item, _idx: usize| i.key) as fn(&Model, &Item, usize) -> u32;
    SelfJoinNode::new(input, key)
}

fn rows(n: &Node, m: &Model) -> usize {
    let mut c = 0;
    n.visit_all(m, &mut |_: [Leaf<'_, Item>; 2]| c += 1);
    c
}

#[test]
fn enumerates_unique_pairs_per_key() {
    let m = Model {
        items: vec![
            Item { key: 1 },
            Item { key: 1 },
            Item { key: 1 },
            Item { key: 2 },
        ],
    };
    let n = node();
    // key 1: C(3,2)=3 pairs; key 2: 0.
    assert_eq!(rows(&n, &m), 3);
}

#[test]
fn incremental_insert_and_retract_match_full_evaluation() {
    let mut rm = Vec::new();
    let mut ins = Vec::new();
    let mut m = Model {
        items: vec![Item { key: 1 }, Item { key: 1 }],
    };
    let mut n = node();
    n.initialize(&m);
    assert_eq!(n.handles().len(), 1);

    // Insert a third key-1 item: two new pairs appear.
    m.items.push(Item { key: 1 });
    n.insert(&m, 0, 2, &mut rm, &mut ins);
    assert_eq!(ins.len(), 2);
    assert_eq!(n.handles().len(), 3);
    assert_eq!(n.handles().len(), rows(&n, &m));

    // Retract it: both pairs disappear.
    m.items.pop();
    n.retract(&m, 0, 2, &mut rm, &mut ins);
    assert_eq!(rm.len(), 2);
    assert_eq!(n.handles().len(), 1);
    assert_eq!(n.handles().len(), rows(&n, &m));
}

// Unique triples: the same node at arity 3 enumerates C(n, 3), not ordered
// Cartesian triples — the uniqueness policy has no arity ceiling.
type TriNode = SelfJoinNode<
    Model,
    Item,
    CollectionNode<Model, Source>,
    u32,
    fn(&Model, &Item, usize) -> u32,
    3,
>;

fn tri_node() -> TriNode {
    let input = CollectionNode::new(
        source(items as fn(&Model) -> &[Item], ChangeSource::Descriptor(0)),
        0,
    );
    let key = (|_s: &Model, i: &Item, _idx: usize| i.key) as fn(&Model, &Item, usize) -> u32;
    SelfJoinNode::new(input, key)
}

fn tri_rows(n: &TriNode, m: &Model) -> usize {
    let mut c = 0;
    n.visit_all(m, &mut |_: [Leaf<'_, Item>; 3]| c += 1);
    c
}

#[test]
fn unique_triples_per_key() {
    let m = Model {
        items: vec![
            Item { key: 1 },
            Item { key: 1 },
            Item { key: 1 },
            Item { key: 1 },
            Item { key: 2 },
        ],
    };
    let n = tri_node();
    // key 1: C(4,3)=4 triples; key 2: 0.
    assert_eq!(tri_rows(&n, &m), 4);
}

#[test]
fn triple_incremental_matches_full_evaluation() {
    let mut rm = Vec::new();
    let mut ins = Vec::new();
    let mut m = Model {
        items: vec![Item { key: 1 }, Item { key: 1 }, Item { key: 1 }],
    };
    let mut n = tri_node();
    n.initialize(&m);
    assert_eq!(n.handles().len(), 1); // C(3,3)=1

    // A fourth key-1 item adds C(3,2)=3 new triples.
    m.items.push(Item { key: 1 });
    n.insert(&m, 0, 3, &mut rm, &mut ins);
    assert_eq!(ins.len(), 3);
    assert_eq!(n.handles().len(), 4);
    assert_eq!(n.handles().len(), tri_rows(&n, &m));

    // Remove the second item: every triple containing it retracts (3 of them).
    m.items.remove(1);
    n.retract(&m, 0, 1, &mut rm, &mut ins);
    assert_eq!(rm.len(), 3);
    assert_eq!(n.handles().len(), 1); // C(3,3)=1 remains
    assert_eq!(n.handles().len(), tri_rows(&n, &m));
}

fn retained_indexes<const N: usize>(
    n: &SelfJoinNode<
        Model,
        Item,
        CollectionNode<Model, Source>,
        u32,
        fn(&Model, &Item, usize) -> u32,
        N,
    >,
    m: &Model,
) -> Vec<[usize; N]> {
    let mut out: Vec<[usize; N]> = n
        .handles()
        .into_iter()
        .map(|h| n.resolve(m, h).expect("live row").map(|leaf| leaf.index))
        .collect();
    out.sort_unstable();
    out
}

fn evaluated_indexes<const N: usize>(
    n: &SelfJoinNode<
        Model,
        Item,
        CollectionNode<Model, Source>,
        u32,
        fn(&Model, &Item, usize) -> u32,
        N,
    >,
    m: &Model,
) -> Vec<[usize; N]> {
    let mut out = Vec::new();
    n.visit_all(m, &mut |row: [Leaf<'_, Item>; N]| {
        out.push(row.map(|leaf| leaf.index))
    });
    out.sort_unstable();
    out
}

fn churn<const N: usize>(
    mut n: SelfJoinNode<
        Model,
        Item,
        CollectionNode<Model, Source>,
        u32,
        fn(&Model, &Item, usize) -> u32,
        N,
    >,
) {
    let mut rm = Vec::new();
    let mut ins = Vec::new();
    let mut m = Model {
        items: (0..12).map(|i| Item { key: i % 3 }).collect(),
    };
    n.initialize(&m);
    assert_eq!(retained_indexes(&n, &m), evaluated_indexes(&n, &m));
    let mut state = 0x9e37_79b9_u32;
    for _ in 0..400 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let index = (state % 12) as usize;
        let key = (state >> 8) % 4;
        n.retract(&m, 0, index, &mut rm, &mut ins);
        m.items[index].key = key;
        n.insert(&m, 0, index, &mut rm, &mut ins);
        let inserted = ins.len();
        n.insert(&m, 0, index, &mut rm, &mut ins);
        assert!(ins.is_empty(), "repeated insertion is a no-op");
        assert_eq!(retained_indexes(&n, &m), evaluated_indexes(&n, &m));
        assert!(inserted <= n.handles().len());
    }
}

#[test]
fn key_churn_keeps_pairs_equal_to_full_evaluation() {
    churn(node());
}

#[test]
fn key_churn_keeps_triples_equal_to_full_evaluation() {
    churn(tri_node());
}

#[test]
fn middle_reinsertion_emits_only_new_triples_in_index_order() {
    let m = Model {
        items: vec![Item { key: 1 }; 5],
    };
    let mut node = tri_node();
    node.initialize(&m);
    let mut removed = Vec::new();
    let mut inserted = node.handles();
    node.retract(&m, 0, 2, &mut removed, &mut inserted);
    assert!(inserted.is_empty());
    assert_eq!(removed.len(), 6);
    assert!(removed.iter().all(|&h| node.resolve(&m, h).is_none()));
    node.insert(&m, 0, 2, &mut removed, &mut inserted);
    assert!(removed.is_empty());
    let triples: Vec<_> = inserted
        .iter()
        .map(|&h| node.resolve(&m, h).unwrap().map(|leaf| leaf.index))
        .collect();
    assert_eq!(
        triples,
        [
            [0, 1, 2],
            [0, 2, 3],
            [0, 2, 4],
            [1, 2, 3],
            [1, 2, 4],
            [2, 3, 4]
        ]
    );
    assert_eq!(retained_indexes(&node, &m), evaluated_indexes(&node, &m));
}
