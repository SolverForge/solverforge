use super::*;
use std::cell::Cell;

#[test]
fn ordering_matches_stable_ranks_and_bounds_each_interrupted_pass() {
    for len in [0, 1, 256, 257, 512, 1025] {
        let source = || (0..len).map(|i| (i * 13 % 19, i)).collect::<Vec<_>>();
        let mut expected = source();
        expected.sort_by_key(|row| row.0);
        for cutoff in 1.. {
            let mut rows = source();
            let count = Cell::new(0);
            let mut polls = 0;
            let result = sort_observed(
                &mut rows,
                |a, b| {
                    count.set(count.get() + 1);
                    a.cmp(b)
                },
                || {
                    assert!(count.replace(0) <= GENERATION_POLL_INTERVAL);
                    polls += 1;
                    polls == cutoff
                },
            );
            if result.is_some() {
                assert_eq!(rows, expected);
                assert_eq!(polls + 1, cutoff);
                assert_eq!(polls == 0, len <= GENERATION_POLL_INTERVAL);
                break;
            }
            assert_eq!(polls, cutoff);
            rows.sort_unstable();
            assert_eq!(rows, expected);
        }
    }
}
