use super::super::{
    RuntimeScalarCursorState, ScalarNeighborhoodLeaf, ScalarNeighborhoodSpec, Scan,
};
use crate::builder::RuntimeScalarSlot;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::scalar_neighborhood::tests::{scalar_director, slot};

#[test]
fn pillar_change_final_destination_owns_the_original_group() {
    let mut director = scalar_director(vec![Some(0), Some(1), Some(0), Some(1)], vec![0, 1, 2]);
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarChange {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
            value_candidate_limit: None,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    assert_eq!(leaf.view().size(&director), 4);
    let mut cursor = leaf.view().open_cursor(&director);
    let solution = director.working_solution();
    cursor
        .state
        .prepare(solution, &mut Scan::new(&mut ()))
        .unwrap();
    let RuntimeScalarCursorState::PillarChange(change) = &cursor.state else {
        unreachable!()
    };
    let original = change.inputs[0].entity_indices.as_ptr();
    let first = cursor.pull_move(solution, &mut ()).unwrap();
    let winner = cursor.pull_move(solution, &mut ()).unwrap();
    assert_eq!(first.entity_indices(), &[0, 2]);
    assert_eq!(winner.entity_indices().as_ptr(), original);
    for _ in 0..2 {
        let next = cursor.pull_move(solution, &mut ()).unwrap();
        assert_eq!(next.entity_indices(), &[1, 3]);
    }
    assert!(cursor.pull_move(solution, &mut ()).is_none());
    drop(cursor);
    let undo = first.do_move(&mut director);
    first.undo_move(&mut director, undo);
    assert!(first.is_doable(&director));
    assert!(winner.is_doable(&director));
    winner.do_move(&mut director);
    assert!(!winner.is_doable(&director));
    assert_eq!(winner.entity_indices().as_ptr(), original);
}

#[test]
fn pillar_swap_sizing_matches_compatible_pair_order() {
    let director = scalar_director(
        vec![Some(0), Some(1), Some(2), Some(0), Some(1), Some(2)],
        vec![0, 1, 2],
    );
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarSwap {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    let expected = [[0, 3, 1, 4], [0, 3, 2, 5], [1, 4, 2, 5]];
    assert_eq!(leaf.view().size(&director), expected.len());
    let mut cursor = leaf.view().open_cursor(&director);
    let solution = director.working_solution();
    for pair in expected {
        let mov = cursor.pull_move(solution, &mut ()).unwrap();
        assert_eq!(mov.entity_indices(), pair);
        assert!(mov.is_doable(&director));
    }
    assert!(cursor.pull_move(solution, &mut ()).is_none());
}
