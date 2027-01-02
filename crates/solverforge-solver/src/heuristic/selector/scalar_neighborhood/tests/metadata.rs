use super::{
    encode_option_debug, tabu_signature, MoveTabuScope, RuntimeScalarRecipe, ScalarSlotRef,
};
use crate::heuristic::r#move::metadata::{scoped_move_identity, NONE_ID, TABU_OP_PILLAR_SWAP};
use crate::heuristic::r#move::MoveTabuSignature;
use crate::heuristic::selector::pillar_support::{PillarRows, SwapRows};
use crate::heuristic::selector::scalar_neighborhood::tests::{scalar_director, slot};

#[test]
fn pillar_swap_merges_only_entity_tokens_not_the_canonical_pair() {
    let director = scalar_director(
        vec![Some(0), Some(1), Some(0), Some(1), Some(0)],
        vec![0, 1],
    );
    let dynamic = slot();
    let slot = ScalarSlotRef::Dynamic(&dynamic);
    let scope = MoveTabuScope::new(0, "value");
    let signature = |left: Vec<usize>, right: Vec<usize>| {
        let opening = PillarRows::pair(left, right);
        tabu_signature(
            &RuntimeScalarRecipe::PillarSwap {
                slot,
                rows: SwapRows::full(&opening, [0, 1]),
            },
            &director,
        )
    };
    let value = |v: usize| scope.value_token(encode_option_debug(Some(&v)));
    let pair = scoped_move_identity(scope, TABU_OP_PILLAR_SWAP, [3, 2, 0, 2, 4, NONE_ID, 1, 3]);
    let expected = MoveTabuSignature::from_self_undoing_identity(scope, pair)
        .with_entity_tokens((0..5).map(|row| scope.entity_token(row)))
        .with_destination_value_tokens([value(0), value(1)]);
    assert_eq!(signature(vec![1, 3], vec![0, 2, 4]), expected);

    let overlap = scoped_move_identity(scope, TABU_OP_PILLAR_SWAP, [2, 2, 0, 2, NONE_ID, 2, 4]);
    let expected = MoveTabuSignature::from_self_undoing_identity(scope, overlap)
        .with_entity_tokens([0, 2, 4].map(|row| scope.entity_token(row)))
        .with_destination_value_tokens([value(0), value(0)]);
    assert_eq!(signature(vec![0, 2], vec![2, 4]), expected);
    assert_eq!(signature(vec![2, 4], vec![0, 2]), expected);
}

#[test]
fn large_pillar_keeps_row_order_in_both_identities_and_tokens() {
    let rows = [1, 2, 4, 5, 6, 8, 10, 11, 12];
    let director = scalar_director(vec![Some(0); 13], vec![0, 1]);
    let dynamic = slot();
    let scope = MoveTabuScope::new(0, "value");
    let signature = super::pillar_change(
        scope,
        &ScalarSlotRef::Dynamic(&dynamic),
        &director,
        &rows,
        Some(1),
    );
    let ids = rows.map(|row| row as u64);
    assert_eq!(&signature.move_id()[5..], &ids);
    assert_eq!(&signature.undo_id()[5..], &ids);
    assert_eq!(
        signature.entity_tokens(),
        ids.map(|id| scope.entity_token(id))
    );
}
