use super::*;
use crate::stats::choice::{Ledger, Observe};
struct StopAt(usize, Ledger);
impl Observe for StopAt {
    fn ledger(&mut self) -> Option<&mut Ledger> {
        Some(&mut self.1)
    }

    fn stopped(&mut self) -> bool {
        self.0 = self.0.saturating_sub(1);
        self.0 == 0
    }
}
#[test]
fn cartesian_preview_charges_nested_probes_to_the_product_only() {
    let mut ledger = Ledger::new(vec![vec![0]], 1);
    let mut scan = super::super::cartesian::Scan {
        work: &mut ledger,
        preview: false,
        cancelled: false,
    };
    scan.product(0, |preview| {
        assert!(preview.ledger().is_none());
        let mut child = crate::stats::choice::ControlOnly(preview);
        assert!(child.ledger().is_none());
        child.meter().unwrap().probes += 7;
        None
    });
    ledger.close_window(true);
    let row = &ledger.report.nodes[0][0];
    assert_eq!((row.attempts, row.failed, row.work.probes), (1, 1, 7));
}

#[test]
fn nested_cartesian_generation_restores_every_active_row_on_stop() {
    let mut graph = Graph::new();
    let a = graph.push(SelectorCompositionNode::Flat(CustomFlat {
        entity: 0,
        values: vec![1, 2],
    }));
    let b = graph.push(SelectorCompositionNode::Flat(CustomFlat {
        entity: 1,
        values: vec![-1],
    }));
    let ab = graph.push(SelectorCompositionNode::Cartesian {
        left: a,
        right: b,
        require_hard_improvement: false,
    });
    let c = graph.push(SelectorCompositionNode::Flat(CustomFlat {
        entity: 2,
        values: vec![-1],
    }));
    graph.push(SelectorCompositionNode::Cartesian {
        left: ab,
        right: c,
        require_hard_improvement: true,
    });
    let mut director = create_nqueens_director(&[0, 0, 0]);
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let score = director.calculate_score();
    for boundary in 1..=16 {
        let mut source = state.borrowed_source();
        let mut control = StopAt(boundary, Ledger::new(source.choice_layout(), 1));
        let mut cursor = source.open_cursor(&mut (), &director, MoveStreamContext::default());
        let id = cursor.pull_observed(&mut director, &mut (), &mut control);
        for row in 0..3 {
            assert_eq!(get_queen_row(director.working_solution(), row, 0), Some(0));
        }
        assert_eq!(director.calculate_score(), score);
        if id.is_some() {
            assert!(boundary > 5);
            assert_ne!(control.0, 0);
            return;
        }
        assert_eq!(control.0, 0);
        control.1.close_window(false);
        let counts = &control.1.report.nodes.last().unwrap()[0];
        assert_eq!(counts.attempts, 0);
        assert_eq!(counts.speculative_work, control.1.meter);
        if counts.speculative_work.opens != 0 {
            assert_ne!(counts.speculative_work.undos, 0);
        }
    }
    panic!("a fresh cursor must reach a valid pair");
}

#[test]
fn limited_union_resumes_the_reserved_preview_without_spending_its_limit() {
    let mut graph = Graph::new();
    let mut children = Vec::new();
    for value in [1, 2] {
        let left = graph.push(SelectorCompositionNode::Flat(CustomFlat {
            entity: 0,
            values: vec![value],
        }));
        let right = graph.push(SelectorCompositionNode::Flat(CustomFlat {
            entity: 1,
            values: vec![-1],
        }));
        children.push(graph.push(SelectorCompositionNode::Cartesian {
            left,
            right,
            require_hard_improvement: false,
        }));
    }
    let union = graph.push(SelectorCompositionNode::Union {
        selection_order: UnionSelectionOrder::StratifiedRandom,
        weighting: UnionWeighting::Equal,
        weights: FixedWeights::compile(&[]),
        children,
    });
    graph.push(SelectorCompositionNode::Limited {
        selector: union,
        selected_count_limit: 1,
    });
    let mut director = create_nqueens_director(&[0, 0]);
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let mut source = state.borrowed_source();
    let mut ledger = Ledger::new(source.choice_layout(), 2);
    ledger.protect_effects = true;
    let mut cursor = source.open_cursor(&mut (), &director, MoveStreamContext::default());
    ledger.slot(1);
    assert!(cursor
        .pull_observed(&mut director, &mut (), &mut ledger)
        .is_none());
    assert!(ledger.policies[union.index()].is_some());
    let reserved = ledger.resume[union.index()].unwrap();
    ledger.close_window(false);
    let id = cursor
        .pull_observed(&mut director, &mut (), &mut ledger)
        .unwrap();
    assert_eq!(cursor.selector_index(id), Some(reserved));
    assert!(ledger.resume[union.index()].is_none());
    assert!(cursor
        .pull_observed(&mut director, &mut (), &mut ledger)
        .is_none());
    cursor.apply_owned_candidate(id, &mut director);
    assert_eq!(
        get_queen_row(director.working_solution(), 0, 0),
        Some(reserved as i64 + 1)
    );
    assert_eq!(
        get_queen_row(director.working_solution(), 1, 0),
        Some(reserved as i64 + 11)
    );
}
