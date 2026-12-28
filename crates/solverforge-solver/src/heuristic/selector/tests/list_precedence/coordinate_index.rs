use super::*;

#[test]
fn indexed_changes_preserve_boundary_then_interior_order() {
    for len in 1..=16 {
        for start in 0..len {
            for end in start..len {
                let block = CriticalBlock::new(0, start, end, len);
                let mut rank = 0;
                for src in [start, end]
                    .into_iter()
                    .take(if start == end { 1 } else { 2 })
                    .chain(start + 1..end)
                {
                    for dst in 0..=len {
                        if dst == src || dst == src + 1 || (src < end && dst == src + 2) {
                            continue;
                        }
                        assert_eq!(non_adjacent_change(block, rank), (src, dst));
                        rank += 1;
                    }
                    if src == end {
                        assert_eq!(rank, block.boundary_change_move_count());
                    }
                }
                assert_eq!(
                    rank + block.adjacent_change_move_count(),
                    block.change_move_count()
                );
                let mut rank = 0;
                for size in 2..=CRITICAL_SUBLIST_MAX_SIZE.min(block.len()) {
                    for src in start..=end + 1 - size {
                        for dst in 0..=len - size {
                            if src == dst {
                                continue;
                            }
                            assert_eq!(
                                critical_sublist_change(start, block.len(), len, rank),
                                (src - start, size, dst)
                            );
                            rank += 1;
                        }
                    }
                }
                assert_eq!(rank, block.sublist_change_move_count());
            }
        }
    }
}

#[test]
fn indexed_windows_preserve_nested_order_including_short_suffixes() {
    for len in 1..=18 {
        let block = CriticalBlock::new(0, 3, len + 2, len + 6);
        let (mut pair, mut adjacent, mut permutation) = (0, 0, 0);
        for i in 0..len {
            for j in i + 1..len {
                assert_eq!(critical_swap(block, pair), (3 + i, 3 + j));
                assert_eq!(critical_reverse(block, pair), (3 + i, 4 + j));
                pair += 1;
            }
            for a in 1..=CRITICAL_SUBLIST_MAX_SIZE {
                for b in 1..=CRITICAL_SUBLIST_MAX_SIZE {
                    if a + b == 2 || i + a + b > len {
                        continue;
                    }
                    assert_eq!(
                        critical_adjacent_sublist_swap(block, adjacent),
                        (3 + i, 3 + i + a, 3 + i + a, 3 + i + a + b)
                    );
                    adjacent += 1;
                }
            }
            for size in 2..=CRITICAL_PERMUTE_MAX_WINDOW_SIZE.min(len - i) {
                for rank in 1..factorial(size) {
                    assert_eq!(
                        critical_permutation(len, permutation),
                        (i, size, nth_permutation(size, rank))
                    );
                    permutation += 1;
                }
            }
        }
        assert_eq!(pair, block.swap_move_count());
        assert_eq!(adjacent, block.adjacent_sublist_swap_move_count());
        assert_eq!(permutation, block.permute_move_count());
    }
}
