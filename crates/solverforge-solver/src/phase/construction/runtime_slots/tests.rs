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
fn queue_interrupts_a_huge_domain_before_publishing_a_partial_ranking() {
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    static CANCEL: AtomicBool = AtomicBool::new(false);
    thread_local! {
        static KEYS: Cell<usize> = const { Cell::new(0) };
    }
    let mut slot = queen_row().with_construction_value_order_key(|_, _, _, value| {
        let count = KEYS.get();
        assert_eq!(value, 7 + count);
        assert!(count < GENERATION_POLL_INTERVAL);
        KEYS.set(count + 1);
        CANCEL.store(true, Ordering::Relaxed);
        Some(0)
    });
    slot.value_source = ValueSource::CountableRange {
        from: 7,
        to: usize::MAX,
    };
    let model: crate::RuntimeModel<NQueensSolution, usize, (), ()> =
        crate::RuntimeModel::new(vec![crate::VariableSlot::Scalar(slot)]);
    let config = ConstructionHeuristicConfig {
        construction_heuristic_type: ConstructionHeuristicType::AllocateToValueFromQueue,
        value_candidate_limit: None,
        ..Default::default()
    };
    let plan = descriptor_placer(
        &config,
        vec![ScalarOrMixedSlotOrder::Scalar {
            construction_slot_index: 0,
        }],
    );
    let director = ScoreDirector::simple(
        NQueensSolution::uninitialized(1),
        create_nqueens_descriptor(),
        |s, _| s.queens.len(),
    );
    let mut cursor = plan.bind(model.providers()).open_cursor(&director);
    let mut stopped = false;
    assert!(cursor
        .next_placement(
            &director,
            |_| panic!("partial placement"),
            || {
                assert!(!stopped);
                stopped = KEYS.get() != 0;
                stopped
            }
        )
        .is_none());
    assert!(stopped);
    assert_eq!(KEYS.get(), GENERATION_POLL_INTERVAL);

    // The phase must not batch an already chunked callback a second time.
    KEYS.set(0);
    CANCEL.store(false, Ordering::Relaxed);
    let mut scope = crate::scope::SolverScope::new(director).with_terminate(Some(&CANCEL));
    scope.initialize_working_solution_as_best();
    assert!(super::placement::solve_descriptor_placement(
        &config,
        model.providers(),
        vec![ScalarOrMixedSlotOrder::Scalar {
            construction_slot_index: 0
        }],
        &mut scope,
    ));
    assert_eq!(KEYS.get(), GENERATION_POLL_INTERVAL);
    assert_eq!(scope.working_solution().queens[0].row, None);
}

#[test]
fn queue_ranks_the_provider_prefix_once_and_keeps_source_ties() {
    use std::cell::Cell;
    thread_local! {
        static CALLS: Cell<usize> = const { Cell::new(0) };
        static KEYS: Cell<usize> = const { Cell::new(0) };
    }
    let slot = queen_row()
        .with_candidate_values(|_, _, _| {
            CALLS.set(CALLS.get() + 1);
            &[7, 3, 5, 1]
        })
        .with_construction_value_order_key(|_, _, _, value| {
            KEYS.set(KEYS.get() + 1);
            Some(if value == 5 { 0 } else { 1 })
        });
    let solution = NQueensSolution::uninitialized(1);
    let slot = ScalarSlotRef::Static(&slot);
    let mut values = super::placement::Values::default();
    values
        .rank(
            slot.construction_candidates(&solution, 0, Some(3)),
            usize::MAX,
            |value| {
                slot.construction_value_order_key(&solution, 0, value)
                    .unwrap()
            },
            || panic!("short domain"),
        )
        .unwrap();
    assert!(values.eq([5, 7, 3]));
    assert_eq!((CALLS.get(), KEYS.get()), (1, 3));
}

#[test]
fn queue_keeps_only_reachable_ranks_but_prices_the_entire_domain() {
    use super::placement::Values;
    use crate::builder::context::scalar::variable::CandidateValues;
    let mut values = Values::default();
    for cap in [1, 3, 300] {
        let calls = std::cell::Cell::new(0);
        values
            .rank(
                CandidateValues::Range(0..4096),
                cap,
                |i| {
                    calls.set(calls.get() + 1);
                    -((i / 2) as i64)
                },
                || false,
            )
            .unwrap();
        assert_eq!(calls.get(), 4096);
        let Values::Prefix(ref rows) = values else {
            panic!("full ranking")
        };
        assert_eq!(rows.len(), cap);
        assert!(rows.capacity() <= (cap * 2).max(4));
        assert!(values
            .by_ref()
            .eq((0..cap).map(|i| 4094 - 2 * (i / 2) + i % 2)));
    }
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
