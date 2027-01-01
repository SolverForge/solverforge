use super::*;
use crate::builder::{ScalarVariableSlot, ValueSource};
use crate::test_utils::{create_nqueens_descriptor, NQueensSolution};
use solverforge_scoring::ScoreDirector;

#[test]
fn optional_completion_spends_the_last_step_before_the_pending_winner() {
    use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Queen",
        |s: &NQueensSolution| s.queens.len(),
        "row",
        |s, i, _| s.queens[i].row.map(|row| row as usize),
        |s, i, _, row| s.queens[i].row = row.map(|row| row as i64),
        ValueSource::EntitySlice {
            values_for_entity: |_, i, _| if i == 0 { &[0] } else { &[] },
        },
        true,
    );
    let model: crate::RuntimeModel<NQueensSolution, usize, Meter, Meter> =
        crate::RuntimeModel::new(vec![crate::VariableSlot::Scalar(slot)]);
    let director = ScoreDirector::simple(
        NQueensSolution::uninitialized(2),
        create_nqueens_descriptor(),
        |s, _| s.queens.len(),
    );
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    scope.calculate_score();
    scope.inphase_step_count_limit = Some(1);
    let config = ConstructionHeuristicConfig {
        construction_heuristic_type: ConstructionHeuristicType::CheapestInsertion,
        ..Default::default()
    };
    solve_global_runtime_slot_scan(
        &config,
        model.providers(),
        vec![],
        vec![ScalarOrMixedSlotOrder::Scalar {
            construction_slot_index: 0,
        }],
        &mut scope,
    );
    assert_eq!(scope.stats().moves_evaluated(), 1);
    assert_eq!(scope.total_step_count(), 1);
    assert_eq!(scope.stats().moves_applied(), 0);
    assert!(scope
        .working_solution()
        .queens
        .iter()
        .all(|q| q.row.is_none()));
}

#[test]
fn global_cheapest_stops_at_the_trial_limit_without_rescoring_the_winner() {
    use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
    let model: crate::RuntimeModel<NQueensSolution, usize, Meter, Meter> =
        crate::RuntimeModel::new(vec![crate::VariableSlot::Scalar(ScalarVariableSlot::new(
            0,
            0,
            "Queen",
            |s: &NQueensSolution| s.queens.len(),
            "row",
            |s, i, _| s.queens[i].row.map(|row| row as usize),
            |s, i, _, row| s.queens[i].row = row.map(|row| row as i64),
            ValueSource::CountableRange {
                from: 0,
                to: usize::MAX,
            },
            false,
        ))]);
    let config = ConstructionHeuristicConfig {
        construction_heuristic_type: ConstructionHeuristicType::CheapestInsertion,
        ..Default::default()
    };
    for score_limit in [true, false] {
        let director = ScoreDirector::simple(
            NQueensSolution::uninitialized(4),
            create_nqueens_descriptor(),
            |s, _| s.queens.len(),
        );
        let mut scope = SolverScope::new(director);
        scope.start_solving();
        scope.calculate_score();
        let before = scope.stats().score_calculations();
        if score_limit {
            scope.inphase_score_calc_count_limit = Some(before + 2);
        } else {
            scope.inphase_move_count_limit = Some(2);
        }
        solve_global_runtime_slot_scan(
            &config,
            model.providers(),
            vec![],
            vec![ScalarOrMixedSlotOrder::Scalar {
                construction_slot_index: 0,
            }],
            &mut scope,
        );
        assert_eq!(scope.stats().moves_evaluated(), 2);
        assert_eq!(scope.stats().score_calculations() - before, 2);
        assert_eq!(scope.stats().moves_applied(), 1);
        assert_eq!(scope.working_solution().queens[0].row, Some(0));
        assert!(scope.working_solution().queens[1..]
            .iter()
            .all(|q| q.row.is_none()));
    }
}
