//! Group-keyed plans under colliding key hashes: the hash-only group index
//! must still pair each group with exactly the rows of its own key.

use std::hash::{Hash, Hasher};

use crate::api::constraint_set::IncrementalConstraint;
use crate::constraint::relational::OperatorTerminal;
use crate::stream::collection_extract::{source, ChangeSource};
use crate::stream::collector::{count, CountAccumulator};
use crate::stream::relational::{
    operator::{
        CollectionNode, ComplementNode, ComplementView, GroupNode, GroupView, JoinNode, Operator,
        Pair,
    },
    EntityKey, GroupEqualPlan, GroupLeft, GroupRight, Leaf,
};
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};

/// A key whose hash ignores its value, so every key shares one hash.
#[derive(Debug, PartialEq, Eq)]
struct Colliding(u32);
impl Hash for Colliding {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        0u8.hash(hasher);
    }
}

struct Model {
    entities: Vec<u32>,
    targets: Vec<u32>,
}
fn entities(m: &Model) -> &[u32] {
    &m.entities
}
fn targets(m: &Model) -> &[u32] {
    &m.targets
}
fn row_key(row: &Leaf<'_, u32>) -> Colliding {
    Colliding(*row.entity)
}
fn value_key(value: &u32) -> Colliding {
    Colliding(*value)
}
fn default(_: &Model, row: &Leaf<'_, u32>) -> i64 {
    -100 - *row.entity as i64
}
type Group<'a, O> = GroupView<'a, Model, O, Colliding, CountAccumulator, (), usize>;
fn complement_weight<O: Operator<Model>>(
    _: &Model,
    row: &ComplementView<'_, Leaf<'_, u32>, Group<'_, O>, i64>,
) -> SoftScore {
    match row {
        ComplementView::Real(pair) => pair
            .right
            .with_result(|n| SoftScore::of(*n as i64 * 10 + pair.right.key.0 as i64)),
        ComplementView::Default(projected) => SoftScore::of(*projected.value),
    }
}
fn join_weight<O: Operator<Model>>(
    _: &Model,
    row: &Pair<Group<'_, O>, Leaf<'_, u32>>,
) -> SoftScore {
    row.left
        .with_result(|n| SoftScore::of(*n as i64 * 10 + *row.right.entity as i64))
}
fn group() -> GroupNode<
    CollectionNode<
        Model,
        impl crate::stream::collection_extract::CollectionExtract<Model, Item = u32>,
    >,
    fn(&Leaf<'_, u32>) -> Colliding,
    crate::stream::collector::CountCollector,
    Colliding,
    CountAccumulator,
    (),
    usize,
> {
    GroupNode::new(
        CollectionNode::new(
            source(
                entities as fn(&Model) -> &[u32],
                ChangeSource::Descriptor(0),
            ),
            0,
        ),
        row_key as fn(&Leaf<'_, u32>) -> Colliding,
        count(),
    )
}
fn target_rows() -> CollectionNode<
    Model,
    impl crate::stream::collection_extract::CollectionExtract<Model, Item = u32>,
> {
    CollectionNode::new(
        source(targets as fn(&Model) -> &[u32], ChangeSource::Descriptor(1)),
        1,
    )
}

/// Steps the model through seeded edits of both collections, checking the
/// incremental score against a full evaluation after every step.
fn churn(c: &mut impl IncrementalConstraint<Model, SoftScore>, m: &mut Model) {
    let mut score = c.initialize(m);
    assert_eq!(score, c.evaluate(m));
    let mut state = 0x9e37_79b9_u32;
    for _ in 0..300 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let descriptor = (state & 1) as usize;
        let len = if descriptor == 0 {
            m.entities.len()
        } else {
            m.targets.len()
        };
        let index = (state >> 1) as usize % len;
        let value = (state >> 9) % 5;
        score = score + c.on_retract(m, index, descriptor);
        if descriptor == 0 {
            m.entities[index] = value;
        } else {
            m.targets[index] = value;
        }
        score = score + c.on_insert(m, index, descriptor);
        assert_eq!(score, c.evaluate(m));
        assert_eq!(c.get_matches(m).len(), c.match_count(m));
    }
}

#[test]
fn complement_pairs_each_target_with_its_own_group_under_colliding_hashes() {
    let tree = ComplementNode::new(
        target_rows(),
        group(),
        GroupEqualPlan::<Colliding, _, GroupRight>::new(EntityKey::new(value_key)),
        default,
    );
    let mut c = OperatorTerminal::new(
        ConstraintRef::new("test", "colliding complement"),
        ImpactType::Reward,
        tree,
        complement_weight,
        false,
    );
    let mut m = Model {
        entities: vec![1, 1, 2, 3],
        targets: vec![1, 2, 4, 4],
    };
    // Targets 1 and 2 meet their groups; both 4s take the default.
    assert_eq!(c.evaluate(&m), SoftScore::of(21 + 12 - 104 - 104));
    churn(&mut c, &mut m);
}

#[test]
fn group_join_pairs_each_group_with_its_own_rows_under_colliding_hashes() {
    let tree = JoinNode::new(
        group(),
        target_rows(),
        GroupEqualPlan::<Colliding, _, GroupLeft>::new(EntityKey::new(value_key)),
    );
    let mut c = OperatorTerminal::new(
        ConstraintRef::new("test", "colliding group join"),
        ImpactType::Reward,
        tree,
        join_weight,
        false,
    );
    let mut m = Model {
        entities: vec![1, 1, 2, 3],
        targets: vec![1, 2, 2, 4],
    };
    assert_eq!(c.evaluate(&m), SoftScore::of(21 + 12 + 12));
    churn(&mut c, &mut m);
}
