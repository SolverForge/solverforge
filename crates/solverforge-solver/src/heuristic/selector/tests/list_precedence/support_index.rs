use super::*;

thread_local! {
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn support_index_skips_earlier_triples() {
    let blocks = [
        CriticalBlock::new(0, 0, 31, 32),
        CriticalBlock::new(1, 0, 31, 32),
    ];
    let support: Vec<_> = (0..32)
        .map(|position| AdjacentSwap {
            entity: 2,
            position,
        })
        .collect();
    let index = SupportIndex::new(&blocks, support);
    let count = index.len();
    assert_eq!(count, 31 * 31 * 32);
    VISITS.set(0);
    let last = index.swaps(&blocks, count - 1);
    assert_eq!(&last[..], &[(0, 30, 31), (1, 30, 31), (2, 31, 32)]);
    assert_eq!(VISITS.get(), index.support.len());
}

#[test]
fn support_index_matches_nested_order_with_exclusions_and_repeated_owners() {
    let blocks = [
        CriticalBlock::new(3, 0, 2, 7),
        CriticalBlock::new(0, 1, 1, 2),
        CriticalBlock::new(3, 4, 6, 7),
        CriticalBlock::new(2, 1, 4, 5),
        CriticalBlock::new(1, 0, 1, 2),
        CriticalBlock::new(3, 0, 2, 7),
    ];
    let all: Vec<_> = [3, 2, 1, 3, 4, 2, 0]
        .into_iter()
        .enumerate()
        .map(|(position, entity)| AdjacentSwap { entity, position })
        .collect();
    for len in 0..=all.len() {
        let support = &all[..len];
        let index = SupportIndex::new(&blocks, support.to_vec());
        let count = index.len();
        let mut expected = Vec::new();
        for block in blocks {
            for i in block.start..block.end {
                let swap = (block.entity, i, i + 1);
                if !expected.contains(&swap) {
                    expected.push(swap);
                }
            }
        }
        let mut offset = 0;
        for (i, &first) in expected.iter().enumerate() {
            for &second in &expected[i + 1..] {
                for third in support {
                    if first.0 == second.0 || [first.0, second.0].contains(&third.entity) {
                        continue;
                    }
                    let actual = index.swaps(&blocks, offset);
                    assert_eq!(&actual[..], &[first, second, third.as_tuple()]);
                    offset += 1;
                }
            }
        }
        assert_eq!(offset, count);
    }
}
