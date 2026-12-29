// Fixed union weights, including disabled children and wide totals.

use super::*;

fn leaf(graph: &mut Graph, entity: usize, len: usize) -> CompositionNodeId {
    graph.push(SelectorCompositionNode::Flat(CustomFlat {
        entity,
        values: (1..=len).map(|value| value as i64).collect(),
    }))
}

fn observe_graph(graph: &Graph, context: MoveStreamContext) -> Vec<(usize, i64)> {
    let mut director = create_nqueens_director(&[0, 0, 0]);
    let state = new_stream_state(graph);
    let mut cursor = open_cursor_with_owned_stream_state(graph, state, &mut (), &director, context);
    observe(&mut cursor, &mut director)
        .into_iter()
        .map(|(_, entity, row)| (entity, row))
        .collect()
}

#[test]
fn a_disabled_child_produces_no_candidates() {
    for seed in [0, 1, 17, 999] {
        let context = MoveStreamContext::new(7, seed, None);
        let mut graph = Graph::new();
        let children = vec![
            leaf(&mut graph, 0, 2),
            leaf(&mut graph, 1, 3),
            leaf(&mut graph, 2, 4),
        ];
        graph.push(SelectorCompositionNode::Union {
            selection_order: UnionSelectionOrder::StratifiedRandom,
            weighting: UnionWeighting::Fixed,
            weights: vec![2, 0, 1],
            children,
        });
        let seen = observe_graph(&graph, context);
        assert_eq!(seen.len(), 2 + 4, "{seen:?}");
        assert!(seen.iter().all(|(entity, _)| *entity != 1), "{seen:?}");
    }
}

#[test]
fn a_disabled_child_is_not_counted_in_the_union_size() {
    // The outer union weighs its children by candidate count. Its inner
    // union disables a three-candidate child, so it must weigh like a union
    // of the two-candidate child alone.
    for seed in [0, 1, 17, 999, 4242] {
        let context = MoveStreamContext::new(3, seed, None);

        let mut with_disabled = Graph::new();
        let inner_children = vec![
            leaf(&mut with_disabled, 0, 2),
            leaf(&mut with_disabled, 1, 3),
        ];
        let inner = with_disabled.push(SelectorCompositionNode::Union {
            selection_order: UnionSelectionOrder::StratifiedRandom,
            weighting: UnionWeighting::Fixed,
            weights: vec![1, 0],
            children: inner_children,
        });
        let other = leaf(&mut with_disabled, 2, 8);
        with_disabled.push(SelectorCompositionNode::Union {
            selection_order: UnionSelectionOrder::StratifiedRandom,
            weighting: UnionWeighting::CandidateCount,
            weights: vec![],
            children: vec![inner, other],
        });

        let mut without = Graph::new();
        let only = leaf(&mut without, 0, 2);
        let inner = without.push(SelectorCompositionNode::Union {
            selection_order: UnionSelectionOrder::StratifiedRandom,
            weighting: UnionWeighting::Fixed,
            weights: vec![1],
            children: vec![only],
        });
        let other = leaf(&mut without, 2, 8);
        without.push(SelectorCompositionNode::Union {
            selection_order: UnionSelectionOrder::StratifiedRandom,
            weighting: UnionWeighting::CandidateCount,
            weights: vec![],
            children: vec![inner, other],
        });

        assert_eq!(
            observe_graph(&with_disabled, context),
            observe_graph(&without, context),
            "seed {seed}"
        );
    }
}

fn weighted_order(
    selection_order: UnionSelectionOrder,
    weights: Vec<u64>,
    seed: u64,
) -> Vec<usize> {
    let mut graph = Graph::new();
    let children = (0..3).map(|entity| leaf(&mut graph, entity, 3)).collect();
    graph.push(SelectorCompositionNode::Union {
        selection_order,
        weighting: UnionWeighting::Fixed,
        weights,
        children,
    });
    observe_graph(&graph, MoveStreamContext::new(7, seed, None))
        .into_iter()
        .map(|(entity, _)| entity)
        .collect()
}

#[test]
fn random_union_reaches_children_above_the_u64_boundary() {
    // All weights fit TOML integers, but their sum is exactly 2^64.
    let quarter = 1_u64 << 62;
    let order = UnionSelectionOrder::Random;
    let mut seen = weighted_order(order, vec![quarter, quarter + 1, 2 * quarter - 1], 0);
    seen.sort_unstable();
    assert_eq!(seen, [0, 0, 0, 1, 1, 1, 2, 2, 2]);

    // With a still larger total, a single 64-bit draw would miss the last interval.
    let mut first = [false; 3];
    for seed in 0..64 {
        first[weighted_order(order, vec![1 << 63; 3], seed)[0]] = true;
    }
    assert_eq!(first, [true; 3]);
}

#[test]
fn stratified_union_preserves_weight_ratios_above_the_u64_boundary() {
    let order = UnionSelectionOrder::StratifiedRandom;
    assert_eq!(
        weighted_order(order, vec![3 << 61, 3 << 61, 2 << 61], 17),
        weighted_order(order, vec![3, 3, 2], 17)
    );
}
