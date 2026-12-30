use super::{descriptor_placer, RuntimeScalarSlot, ScalarOrMixedSlotOrder};
use crate::builder::{ScalarVariableSlot, ValueSource};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::MoveCursor;
use crate::phase::construction::{EntityPlacer, EntityPlacerCursor};
use crate::test_utils::{create_nqueens_descriptor, NQueensSolution};
use solverforge_scoring::ScoreDirector;

#[test]
fn descriptor_winners_borrow_frozen_slots_after_recycling() {
    let slot = || {
        RuntimeScalarSlot::Static(ScalarVariableSlot::new(
            0,
            0,
            "Queen",
            |s: &NQueensSolution| s.queens.len(),
            "row",
            |s, i, _| s.queens[i].row.map(|row| row as usize),
            |s, i, _, row| s.queens[i].row = row.map(|row| row as i64),
            ValueSource::CountableRange { from: 0, to: 2 },
            false,
        ))
    };
    let slots = [slot(), slot()];
    let plan = descriptor_placer(
        &Default::default(),
        vec![ScalarOrMixedSlotOrder::Scalar {
            scalar_index: 1,
            construction_slot_index: 7,
        }],
    );
    let mut director = ScoreDirector::simple(
        NQueensSolution::uninitialized(2),
        create_nqueens_descriptor(),
        |s, _| s.queens.len(),
    );
    let mut cursor = plan.bind(&slots).open_cursor(&director);
    for entity in 0..2 {
        let mut placement = cursor
            .next_placement(&director, |_| false, || false)
            .unwrap();
        let candidates = placement.candidates_mut();
        let first = candidates
            .next_candidate(director.working_solution())
            .unwrap();
        let second = candidates
            .next_candidate(director.working_solution())
            .unwrap();
        assert!(candidates.release_candidate(first));
        let winner = candidates.take_candidate(second);
        cursor.recycle(placement);
        assert!(std::ptr::eq(winner.slot(), &slots[1]));
        assert_eq!((winner.entity_index(), winner.value()), (entity, 1));
        let undo = winner.do_move(&mut director);
        assert_eq!(director.working_solution().queens[entity].row, Some(1));
        winner.undo_move(&mut director, undo);
        assert_eq!(director.working_solution().queens[entity].row, None);
        winner.do_move(&mut director);
    }
}
