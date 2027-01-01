use super::{descriptor_placer, ScalarOrMixedSlotOrder};
use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::builder::{ScalarVariableSlot, ValueSource};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::MoveCursor;
use crate::phase::construction::{EntityPlacer, EntityPlacerCursor};
use crate::test_utils::{create_nqueens_descriptor, NQueensSolution};
use solverforge_config::{ConstructionHeuristicConfig, ConstructionHeuristicType};
use solverforge_scoring::ScoreDirector;

fn queen_row() -> ScalarVariableSlot<NQueensSolution> {
    ScalarVariableSlot::new(
        0,
        0,
        "Queen",
        |s: &NQueensSolution| s.queens.len(),
        "row",
        |s, i, _| s.queens[i].row.map(|row| row as usize),
        |s, i, _, row| s.queens[i].row = row.map(|row| row as i64),
        ValueSource::CountableRange { from: 0, to: 2 },
        false,
    )
}

#[test]
fn descriptor_winners_borrow_frozen_slots_after_recycling() {
    let slot = || crate::VariableSlot::Scalar(queen_row());
    let model: crate::RuntimeModel<NQueensSolution, usize, (), ()> =
        crate::RuntimeModel::new(vec![slot(), slot()]);
    let crate::VariableSlot::Scalar(original) = &model.variables()[1] else {
        panic!()
    };
    let plan = descriptor_placer(
        &Default::default(),
        vec![ScalarOrMixedSlotOrder::Scalar {
            construction_slot_index: 1,
        }],
    );
    let mut director = ScoreDirector::simple(
        NQueensSolution::uninitialized(2),
        create_nqueens_descriptor(),
        |s, _| s.queens.len(),
    );
    let mut cursor = plan.bind(model.providers()).open_cursor(&director);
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
        assert!(
            matches!(winner.slot(), ScalarSlotRef::Static(slot) if std::ptr::eq(slot,original))
        );
        assert_eq!((winner.entity_index(), winner.value()), (entity, 1));
        let undo = winner.do_move(&mut director);
        assert_eq!(director.working_solution().queens[entity].row, Some(1));
        winner.undo_move(&mut director, undo);
        assert_eq!(director.working_solution().queens[entity].row, None);
        winner.do_move(&mut director);
    }
}

#[test]
fn first_fit_revisits_an_empty_domain_after_a_later_commit() {
    let slot = queen_row().with_candidate_values(|s, entity, _| match entity {
        0 if s.queens[1].row == Some(1) => &[0],
        0 => &[],
        _ => &[1],
    });
    let model: crate::RuntimeModel<NQueensSolution, usize, (), ()> =
        crate::RuntimeModel::new(vec![crate::VariableSlot::Scalar(slot)]);
    let plan = descriptor_placer(
        &ConstructionHeuristicConfig {
            construction_heuristic_type: ConstructionHeuristicType::FirstFit,
            ..Default::default()
        },
        vec![ScalarOrMixedSlotOrder::Scalar {
            construction_slot_index: 0,
        }],
    );
    let mut director = ScoreDirector::simple(
        NQueensSolution::uninitialized(2),
        create_nqueens_descriptor(),
        |s, _| s.queens.len(),
    );
    let mut cursor = plan.bind(model.providers()).open_cursor(&director);
    for entity in [1, 0] {
        let mut placement = cursor
            .next_placement(&director, |_| false, || false)
            .unwrap();
        let candidates = placement.candidates_mut();
        let id = candidates
            .next_candidate(director.working_solution())
            .unwrap();
        let winner = candidates.take_candidate(id);
        assert_eq!((winner.entity_index(), winner.value()), (entity, entity));
        winner.do_move(&mut director);
        cursor.recycle(placement);
        assert_eq!(
            director.working_solution().queens[entity].row,
            Some(entity as i64)
        );
    }
    assert!(cursor
        .next_placement(&director, |_| false, || false)
        .is_none());
}

#[test]
fn live_refresh_advances_past_rejected_placements_without_a_commit() {
    let slot = queen_row().with_construction_entity_order_key(|_, entity, _| Some(entity as i64));
    let model: crate::RuntimeModel<NQueensSolution, usize, (), ()> =
        crate::RuntimeModel::new(vec![crate::VariableSlot::Scalar(slot)]);
    let plan = descriptor_placer(
        &ConstructionHeuristicConfig {
            construction_heuristic_type: ConstructionHeuristicType::FirstFitDecreasing,
            ..Default::default()
        },
        vec![ScalarOrMixedSlotOrder::Scalar {
            construction_slot_index: 0,
        }],
    );
    let director = ScoreDirector::simple(
        NQueensSolution::uninitialized(2),
        create_nqueens_descriptor(),
        |s, _| s.queens.len(),
    );
    let mut cursor = plan.bind(model.providers()).open_cursor(&director);
    for entity in [1, 0] {
        let mut placement = cursor
            .next_placement(&director, |_| false, || false)
            .unwrap();
        assert_eq!(placement.entity_ref.entity_index, entity);
        let candidates = placement.candidates_mut();
        for _ in 0..2 {
            let id = candidates
                .next_candidate(director.working_solution())
                .unwrap();
            assert!(candidates.release_candidate(id));
        }
        assert!(candidates
            .next_candidate(director.working_solution())
            .is_none());
        cursor.recycle(placement);
    }
    assert!(cursor
        .next_placement(&director, |_| false, || false)
        .is_none());
    assert!(director
        .working_solution()
        .queens
        .iter()
        .all(|q| q.row.is_none()));
}
