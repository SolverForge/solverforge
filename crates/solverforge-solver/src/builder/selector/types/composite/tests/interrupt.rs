use super::*;
use crate::stats::choice::Observe;
struct StopAt(usize);
impl Observe for StopAt {
    fn stopped(&mut self) -> bool {
        self.0 = self.0.saturating_sub(1);
        self.0 == 0
    }
}
#[test]
fn nested_generation_restores_every_active_row_on_stop() {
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
    let mut state = SelectorCompositionState::new(graph);
    let score = director.calculate_score();
    for boundary in 1..=16 {
        let mut source = state.borrowed_source();
        let mut cursor = source.open_cursor(&mut (), &director, MoveStreamContext::default());
        let mut control = StopAt(boundary);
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
    }
    panic!("a fresh cursor must reach a valid pair");
}
