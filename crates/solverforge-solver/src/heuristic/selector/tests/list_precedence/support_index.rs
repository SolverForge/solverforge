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
    let index = SupportIndex::new(&blocks, support, &mut ()).unwrap();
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
        let index = SupportIndex::new(&blocks, support.to_vec(), &mut ()).unwrap();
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

#[test]
fn ruin_index_preserves_pair_then_position_order_for_arbitrary_pulls() {
    let all = [
        CriticalBlock::new(1, 2, 4, 9),
        CriticalBlock::new(0, 0, 0, 1),
        CriticalBlock::new(1, 7, 8, 9),
        CriticalBlock::new(3, 1, 5, 6),
        CriticalBlock::new(2, 1, 1, 2),
    ];
    for len in 0..=all.len() {
        let blocks = &all[..len];
        let mut expected = Vec::new();
        for (i, first) in blocks.iter().enumerate() {
            for second in &blocks[i + 1..] {
                for x in first.start..=first.end {
                    for y in second.start..=second.end {
                        let mut sources = RuinSources::new();
                        sources.push(first.entity, [x]);
                        sources.push(second.entity, [y]);
                        expected.push(sources);
                    }
                }
            }
        }
        let index = RuinIndex::new(blocks);
        assert_eq!(index.len(), expected.len());
        for (ordinal, sources) in expected.into_iter().enumerate().rev() {
            assert_eq!(index.sources(blocks, ordinal), sources);
        }
    }
}

#[test]
fn support_edges_keep_first_discovery_order_across_both_directions() {
    use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
    let routes = [vec![0, 1], vec![], vec![2, 3, 4, 5], vec![6, 7]];
    let graph = build_precedence_route_graph(
        &routes,
        &(0..9).collect::<Vec<usize>>(),
        |_, node, out| match node {
            0 => out.extend([4, 8, 3]),
            1 => out.extend([2, 5]),
            6 => out.push(0),
            7 => out.push(1),
            _ => {}
        },
        |_| routes.len(),
        |r, i| r[i].len(),
        |r, i, j| r[i].get(j).copied(),
    );
    let block = CriticalBlock::new(0, 0, 1, 2);
    let swaps = support_adjacent_swaps(&[block, block], &graph, &mut ()).unwrap();
    assert_eq!(
        swaps
            .into_iter()
            .map(AdjacentSwap::as_tuple)
            .collect::<Vec<_>>(),
        [(2, 1, 2), (2, 2, 3), (2, 0, 1), (3, 0, 1)]
    );
}
