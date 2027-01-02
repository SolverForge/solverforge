use super::*;

#[test]
fn enumerate_2opt_count() {
    let patterns = enumerate_reconnections(2);
    assert_eq!(patterns.len(), 1);
    assert!(patterns[0].should_reverse(1));
}

#[test]
fn enumerate_3opt_count() {
    let patterns = enumerate_reconnections(3);
    assert_eq!(patterns.len(), 7);
}

#[test]
fn enumerate_matches_static_3opt() {
    let dynamic = enumerate_reconnections(3);
    assert_eq!(dynamic, THREE_OPT_RECONNECTIONS);
    assert!(std::ptr::eq(
        reconnection_patterns(3).as_ref(),
        THREE_OPT_RECONNECTIONS
    ));
}

#[test]
fn reconnections_keep_lexicographic_order_then_ascending_masks() {
    for k in 2..=5 {
        let patterns = enumerate_reconnections(k);
        for pair in patterns.windows(2) {
            let key = |p: &KOptReconnection| (p.segment_order, p.reverse_mask);
            assert!(key(&pair[0]) < key(&pair[1]));
        }
        for p in patterns {
            let mut ids = p.segment_order;
            ids[1..k].sort_unstable();
            assert!(ids[..=k].iter().copied().eq(0..=k as u8));
            assert_eq!(p.reverse_mask & 1, 0);
            assert!(p.reverse_mask < 1 << k);
        }
    }
}

#[test]
fn enumerate_4opt_count() {
    let patterns = enumerate_reconnections(4);
    assert_eq!(patterns.len(), 47);
}

#[test]
fn enumerate_5opt_count() {
    let patterns = enumerate_reconnections(5);
    assert_eq!(patterns.len(), 383);
}

#[test]
fn no_identity_in_patterns() {
    for k in 2..=5 {
        let patterns = enumerate_reconnections(k);
        for p in &patterns {
            assert!(!p.is_identity(), "Found identity in {}-opt patterns", k);
        }
    }
}

#[test]
fn static_patterns_not_identity() {
    for p in THREE_OPT_RECONNECTIONS {
        assert!(!p.is_identity());
    }
}

#[test]
fn three_opt_pattern_three_swaps_middle_segments_without_reversal() {
    let swap_pattern = &THREE_OPT_RECONNECTIONS[3];
    assert_eq!(swap_pattern.segment_at(1), 2);
    assert_eq!(swap_pattern.segment_at(2), 1);
    assert!(!swap_pattern.should_reverse(1));
    assert!(!swap_pattern.should_reverse(2));
}
