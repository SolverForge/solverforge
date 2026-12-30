use super::*;
use crate::stats::choice::{Cost, Ledger, Trial};

fn leaf(graph: &mut Graph, entity: usize, values: Vec<i64>) -> CompositionNodeId {
    graph.push(SelectorCompositionNode::Flat(CustomFlat { entity, values }))
}

fn product(
    graph: &mut Graph,
    left: CompositionNodeId,
    right: CompositionNodeId,
) -> CompositionNodeId {
    graph.push(SelectorCompositionNode::Cartesian {
        left,
        right,
        require_hard_improvement: false,
    })
}

#[test]
fn skipped_legs_share_one_preview_and_terminal_pulls_cost_work() {
    let mut graph = Graph::new();
    let left = leaf(&mut graph, 0, vec![0, 1]);
    let right = leaf(&mut graph, 1, vec![0, -1]);
    let pair = product(&mut graph, left, right);
    let root = graph.push(SelectorCompositionNode::Union {
        selection_order: UnionSelectionOrder::Sequential,
        weighting: UnionWeighting::Fixed,
        weights: vec![1],
        children: vec![pair],
    });
    let mut director = create_nqueens_director(&[0, 0]);
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let mut source = state.borrowed_source();
    let mut ledger = Ledger::new(source.choice_layout(), 1);
    let mut cursor = source.open_cursor(&mut (), &director, MoveStreamContext::default());
    let id = cursor
        .pull_observed(&mut director, &mut (), &mut ledger)
        .unwrap();
    assert_eq!(get_queen_row(director.working_solution(), 0, 0), Some(0));
    // Two pulls and two doability checks per leg, one preview for both right pulls.
    let first = Cost {
        probes: 8,
        opens: 1,
        endpoints: 1,
        undos: 1,
        ..Cost::default()
    };
    assert_eq!(ledger.meter, first);
    ledger.consume(0, Trial::Retain(id.index()));
    for node in [pair, root] {
        assert_eq!(ledger.report.nodes[node.index()][0].work, first);
    }
    assert!(cursor
        .pull_observed(&mut director, &mut (), &mut ledger)
        .is_none());
    ledger.close_window(true);
    cursor.apply_owned_candidate(id, &mut director);
    assert_eq!(get_queen_row(director.working_solution(), 1, 0), Some(11));
    ledger.commit(id.index(), None, |_, _, _| {});
    assert_eq!(ledger.report.commits, 1);
    for node in [pair, root] {
        let counts = &ledger.report.nodes[node.index()][0];
        assert_eq!(
            (counts.attempts, counts.failed, counts.committed),
            (2, 1, 1)
        );
        assert_eq!(
            counts.work,
            Cost {
                probes: 10,
                endpoints: 2,
                undos: 2,
                ..first
            }
        );
    }
}

#[test]
fn nested_choice_is_not_double_counted() {
    let mut graph = Graph::new();
    let a = leaf(&mut graph, 0, vec![1]);
    let b = leaf(&mut graph, 0, vec![2]);
    let union = graph.push(SelectorCompositionNode::Union {
        selection_order: UnionSelectionOrder::StratifiedRandom,
        weighting: UnionWeighting::Fixed,
        weights: vec![1, 1],
        children: vec![a, b],
    });
    let right = leaf(&mut graph, 1, vec![-1]);
    let inner = product(&mut graph, union, right);
    let last = leaf(&mut graph, 2, vec![-1]);
    let root = product(&mut graph, inner, last);
    let mut director = create_nqueens_director(&[0, 0, 0]);
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let mut source = state.borrowed_source();
    let mut ledger = Ledger::new(source.choice_layout(), 2);
    ledger.protect_effects = true;
    let context = MoveStreamContext::new(7, 42, None);
    let expected = {
        let mut cursor = source.open_cursor(&mut (), &director, context);
        let id = cursor
            .next_candidate_with_resources(&mut director, &mut ())
            .unwrap();
        let candidate = cursor.candidate(id).unwrap();
        let undo = candidate.do_move(&mut director);
        let rows: [_; 3] =
            std::array::from_fn(|i| get_queen_row(director.working_solution(), i, 0));
        candidate.undo_move(&mut director, undo);
        rows
    };
    let mut cursor = source.open_cursor(&mut (), &director, context);
    ledger.slot(1);
    assert!(cursor
        .pull_observed(&mut director, &mut (), &mut ledger)
        .is_none());
    assert!(ledger.deferred);
    assert_eq!(ledger.meter, Cost::default());
    ledger.close_window(false);
    let id = cursor
        .pull_observed(&mut director, &mut (), &mut ledger)
        .unwrap();
    ledger.consume(0, Trial::Retain(id.index()));
    cursor.apply_owned_candidate(id, &mut director);
    ledger.commit(id.index(), None, |node, _, _| {
        assert_eq!(node, root.index())
    });
    assert_eq!(
        expected,
        std::array::from_fn(|i| get_queen_row(director.working_solution(), i, 0))
    );
    assert!(ledger.policies[union.index()].is_none());
    assert_eq!(
        ledger.report.consumed,
        [(root.index(), 0, 1, true, Trial::Retain(id.index()))]
    );
    let outer = &ledger.report.nodes[root.index()][0];
    assert_eq!(outer.committed, 1);
    assert_eq!(outer.work, ledger.meter);
    assert_eq!(outer.work.opens, 2);
    assert_eq!(outer.work.probes, 8);
    assert_eq!(outer.work.scores, 0);
}
