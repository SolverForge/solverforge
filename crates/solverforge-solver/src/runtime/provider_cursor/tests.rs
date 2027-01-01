use super::*;

#[test]
fn native_draws_transfer_non_clone_sources_in_first_draw_order() {
    struct Payload(usize);
    for order in [
        SelectionOrder::Original,
        SelectionOrder::Shuffled,
        SelectionOrder::Random,
    ] {
        let context = MoveStreamContext::new(5, 37, None).with_selection_order(order);
        let mut expected = Vec::new();
        for offset in 0..13 {
            let index = context.selection_index(offset, 17, 91);
            if !expected.contains(&index) {
                expected.push(index);
            }
        }
        let mut state = NormalizedCandidates::<()>::default();
        let mut result = Vec::new();
        normalize_draws(
            context,
            (0..17).map(Payload).collect(),
            91,
            13,
            &mut state,
            |batch, _| result.extend(batch),
        );
        assert_eq!(
            result
                .into_iter()
                .map(|payload| payload.0)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            state.counts.duplicate_filtered as usize,
            13 - expected.len()
        );
        if order == SelectionOrder::Random {
            assert!(state.counts.duplicate_filtered > 0);
        }
    }
}
