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
fn split_pillars_keep_first_seen_order_across_nested_products() {
    use super::super::cartesian::combined_entity_indices;

    let left = combined_entity_indices((&[4, 2], &[0, 7]), (&[7, 3], &[4, 5]));
    let right = combined_entity_indices((&[2], &[6]), (&[1], &[6, 8]));
    assert_eq!(left.as_slice(), &[4, 2, 0, 7, 3, 5]);
    assert_eq!(right.as_slice(), &[2, 6, 1, 8]);
    let nested = combined_entity_indices((&left, &[]), (&right, &[]));
    assert_eq!(nested.as_slice(), &[4, 2, 0, 7, 3, 5, 6, 1, 8]);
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
        weights: FixedWeights::compile(&[1]),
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
fn retained_slots_recycle_rejections_without_reviving_selected_siblings() {
    let mut graph = Graph::new();
    let a = leaf(&mut graph, 0, vec![1, 2]);
    let b = leaf(&mut graph, 1, vec![3]);
    let ab = product(&mut graph, a, b);
    let c = leaf(&mut graph, 2, vec![4, 5, 6]);
    product(&mut graph, ab, c);
    let mut director = create_nqueens_director(&[0; 3]);
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let mut source = state.borrowed_source();
    let mut cursor = source.open_cursor(&mut (), &director, MoveStreamContext::default());
    let [winner, rejected, sibling] = std::array::from_fn(|_| {
        cursor
            .next_candidate_with_resources(&mut director, &mut ())
            .unwrap()
    });
    assert!(cursor.release_candidate(rejected));
    let selected = cursor.take_candidate(winner);
    let next = cursor
        .next_candidate_with_resources(&mut director, &mut ())
        .unwrap();
    assert!(cursor.candidate(rejected).is_none());
    assert!(cursor.candidate(sibling).is_none());
    assert!(!cursor.release_candidate(sibling));
    let candidate = cursor.candidate(next).unwrap();
    let undo = candidate.do_move(&mut director);
    assert_eq!(get_queen_row(director.working_solution(), 0, 0), Some(2));
    candidate.undo_move(&mut director, undo);
    drop(cursor);
    selected.apply_owned(&mut director);
    assert_eq!(get_queen_row(director.working_solution(), 0, 0), Some(1));
}

#[test]
fn nested_choice_is_not_double_counted() {
    let mut graph = Graph::new();
    let a = leaf(&mut graph, 0, vec![1]);
    let b = leaf(&mut graph, 0, vec![2]);
    let union = graph.push(SelectorCompositionNode::Union {
        selection_order: UnionSelectionOrder::StratifiedRandom,
        weighting: UnionWeighting::Fixed,
        weights: FixedWeights::compile(&[1, 1]),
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
#[test]
fn winner_transfers_preview_signature_without_draining_siblings() {
    let mut graph = Graph::new();
    let a = leaf(&mut graph, 0, vec![1]);
    let b = leaf(&mut graph, 1, vec![2]);
    let c = leaf(&mut graph, 2, vec![3, 4]);
    let ab = product(&mut graph, a, b);
    let abc = product(&mut graph, ab, c);
    let limited = graph.push(SelectorCompositionNode::Limited {
        selector: abc,
        selected_count_limit: 2,
    });
    graph.push(SelectorCompositionNode::Union {
        selection_order: UnionSelectionOrder::Sequential,
        weighting: UnionWeighting::Fixed,
        weights: FixedWeights::compile(&[1]),
        children: vec![limited],
    });
    let mut director = create_nqueens_director(&[0; 3]);
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let mut source = state.borrowed_source();
    let mut cursor = source.open_cursor(&mut (), &director, MoveStreamContext::new(1, 2, None));
    let [id, sibling] = std::array::from_fn(|_| {
        cursor
            .next_candidate_with_resources(&mut director, &mut ())
            .unwrap()
    });
    use crate::heuristic::r#move::metadata::compose_sequential_tabu_signature;
    let prefix = compose_sequential_tabu_signature(
        "cartesian_product",
        &grouped_row_move(0, 1).tabu_signature(&director),
        &grouped_row_move(1, 2).tabu_signature(&director),
    );
    let [original, other] = [(id, 3), (sibling, 4)].map(|(key, row)| {
        let candidate = cursor.candidate(key).unwrap();
        let signature = candidate.tabu_signature(&director);
        let expected = compose_sequential_tabu_signature(
            "cartesian_product",
            &prefix,
            &grouped_row_move(2, row).tabu_signature(&director),
        );
        assert_eq!(signature.as_ref(), &expected);
        assert!(signature.move_id.spilled());
        signature.move_id().as_ptr()
    });
    let signature = cursor.take_retained_signature(id).unwrap();
    assert_eq!(signature.move_id().as_ptr(), original);
    assert!(cursor.take_retained_signature(id).is_none());
    let loser = cursor.candidate(sibling).unwrap();
    assert_eq!(loser.tabu_signature(&director).move_id().as_ptr(), other);
    assert!(cursor.release_candidate(sibling));
    assert!(cursor.candidate(id).is_some());
    cursor.apply_owned_candidate(id, &mut director);
    for i in 0..3 {
        assert_eq!(
            get_queen_row(director.working_solution(), i, 0),
            Some(i as i64 + 1)
        );
    }
}

// Every leaf edits row 0, so each signature records the preview it was built on.
fn assert_nested_preview_signatures(left_nested: bool) {
    use super::super::cartesian::{CartesianSizes, Scan, SelectorCompositionCartesianCursor};
    use crate::heuristic::r#move::metadata::compose_sequential_tabu_signature;
    use crate::heuristic::r#move::MoveTabuSignature;
    use std::borrow::Cow;

    let compose = |left: &MoveTabuSignature, right: &MoveTabuSignature| {
        compose_sequential_tabu_signature("cartesian_product", left, right)
    };
    let mut graph = Graph::new();
    let a = leaf(&mut graph, 0, vec![1]);
    let b = leaf(&mut graph, 0, vec![-1]);
    let c = leaf(&mut graph, 0, vec![-1, 4]);
    let (left, right) = if left_nested {
        (product(&mut graph, a, b), c)
    } else {
        (a, product(&mut graph, b, c))
    };
    product(&mut graph, left, right);

    let mut director = create_nqueens_director(&[0]);
    let context = MoveStreamContext::new(1, 2, None);
    let state = new_stream_state(&graph);
    // The root's own cursor stays idle; this one drives the same open children.
    let mut arena = open_cursor_with_owned_stream_state(&graph, state, &mut (), &director, context);
    let mut cursor = SelectorCompositionCartesianCursor::new(
        false,
        left,
        right,
        context,
        CartesianSizes::default(),
    );
    for last in [21, 4] {
        let id = cursor
            .next(
                &mut arena,
                &mut director,
                &mut (),
                &mut Scan {
                    work: &mut (),
                    preview: true,
                    cancelled: false,
                },
            )
            .unwrap();
        assert_eq!(get_queen_row(director.working_solution(), 0, 0), Some(0));

        let mut oracle = create_nqueens_director(&[0]);
        let [first, middle, last] = [1, 11, last].map(|row| {
            let mov = grouped_row_move(0, row);
            let signature = mov.tabu_signature(&oracle).into_owned();
            mov.apply_owned(&mut oracle);
            signature
        });
        let (prefix, expected) = if left_nested {
            let prefix = compose(&first, &middle);
            let expected = compose(&prefix, &last);
            (prefix, expected)
        } else {
            let expected = compose(&first, &compose(&middle, &last));
            (first, expected)
        };

        let active = cursor.active_left().unwrap();
        let leaf_signature = cursor.active_leaf_signature();
        assert_eq!(
            leaf_signature.is_none(),
            left_nested,
            "only a flat prefix may keep a signature in the row"
        );
        let lent = arena.prefix_signature(active, leaf_signature).unwrap();
        assert_eq!(lent, &prefix);
        if left_nested {
            let view = arena.view(active).unwrap();
            let Cow::Borrowed(stored) = view.tabu_signature(&director) else {
                panic!("a retained pair must lend its signature")
            };
            assert!(std::ptr::eq(lent, stored));
        }
        let pair = arena.view(cursor.handle(id).unwrap()).unwrap();
        assert_eq!(pair.tabu_signature(&director).as_ref(), &expected);
    }
}

#[test]
fn left_nested_pair_lends_its_preview_signature_to_every_right_sibling() {
    assert_nested_preview_signatures(true);
}

#[test]
fn right_nested_pair_composes_signatures_under_the_left_preview() {
    assert_nested_preview_signatures(false);
}

#[test]
fn nested_cartesian_unwinds_every_prefix_and_drains_only_the_winner() {
    use crate::builder::selector::types::CompositionView;
    let mut graph = Graph::new();
    let [a, b, c, d, e, f, g, h] = std::array::from_fn(|i| {
        leaf(
            &mut graph,
            i,
            if i == 7 {
                vec![8, 9]
            } else {
                vec![i as i64 + 1]
            },
        )
    });
    let ab = product(&mut graph, a, b);
    let abc = product(&mut graph, ab, c);
    let de = product(&mut graph, d, e);
    let gh = product(&mut graph, g, h);
    let fgh = product(&mut graph, f, gh);
    let right = product(&mut graph, de, fgh);
    product(&mut graph, abc, right);
    let mut director = create_nqueens_director(&[0; 8]);
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let mut source = state.borrowed_source();
    let mut cursor = source.open_cursor(&mut (), &director, MoveStreamContext::new(1, 2, None));
    let id = cursor
        .next_candidate_with_resources(&mut director, &mut ())
        .unwrap();
    let sibling = cursor
        .next_candidate_with_resources(&mut director, &mut ())
        .unwrap();
    let CompositionView::Sequential(pair) = cursor.candidate(id).unwrap() else {
        panic!()
    };
    for (side, start, len) in [(0, 0, 3), (1, 3, 5)] {
        for prefix in 0..=len {
            let mut applied = 0;
            let undo = pair.apply_side(side, &mut director, |m, d| {
                if applied == prefix {
                    return None;
                }
                assert_eq!(m.entity_indices(), &[start + applied]);
                applied += 1;
                Some(m.do_move(d))
            });
            assert_eq!(applied, prefix);
            let mut last = None;
            pair.undo_side(side, &mut director, undo, |m, d, u| {
                last = Some(m.entity_indices()[0]);
                m.undo_move(d, u);
            });
            assert_eq!(last, (prefix == len).then_some(start + len - 1));
            assert!(director
                .working_solution()
                .queens
                .iter()
                .all(|q| q.row == Some(0)));
        }
    }
    let trace = pair.candidate_trace_identity().unwrap();
    let signature = pair.tabu_signature(&director).into_owned();
    let selected = cursor.take_candidate(id);
    assert!(cursor.candidate(sibling).is_none());
    assert!(!cursor.release_candidate(sibling));
    drop(cursor);
    assert_eq!(selected.candidate_trace_identity().unwrap(), trace);
    assert_eq!(selected.tabu_signature(&director).as_ref(), &signature);
    selected.apply_owned(&mut director);
    for i in 0..8 {
        assert_eq!(
            get_queen_row(director.working_solution(), i, 0),
            Some(i as i64 + 1)
        );
    }
}
