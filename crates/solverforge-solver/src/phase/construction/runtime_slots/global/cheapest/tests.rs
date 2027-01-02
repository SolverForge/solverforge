use super::*;
use crate::builder::{ScalarVariableSlot, ValueSource};
use crate::test_utils::{create_nqueens_descriptor, NQueensSolution};
use solverforge_scoring::ScoreDirector;

#[test]
fn global_snapshot_yields_to_pending_change_before_any_trial() {
    use crate::manager::SolverRuntime;
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    use crate::realtime::problem_change::ClosureProblemChange;
    let runtime = SolverRuntime::detached();
    let mut scope = SolverScope::new(crate::test_utils::create_simple_nqueens_director(1))
        .with_runtime(Some(runtime));
    scope.start_solving();
    let mut phase = PhaseScope::new(&mut scope, 0);
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Queen",
        |s: &NQueensSolution| s.queens.len(),
        "row",
        |s, i, _| s.queens[i].row.map(|row| row as usize),
        |_, _, _, _| panic!("unexpected trial"),
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0; GENERATION_POLL_INTERVAL + 1],
        },
        false,
    );
    runtime
        .submit_problem_change_for_test(Box::new(ClosureProblemChange::<NQueensSolution, _>::new(
            "queued",
            |_| panic!("only the runner drains changes"),
        )))
        .unwrap();
    let mut values = Default::default();
    assert!(candidate_values(
        ScalarSlotRef::Static(&slot),
        0,
        None,
        None,
        &mut phase,
        &mut values
    )
    .is_none());
    assert!(values.is_empty());
    assert!(phase.solver_scope().yielded_to_parent());
    assert_eq!(phase.solver_scope().stats().moves_evaluated(), 0);
}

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
fn global_scalar_final_progress_cancellation_overrides_exact_allowance() {
    use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
    use crate::manager::SolverTerminalReason;
    use crate::scope::{SolverProgressKind, SolverProgressRef};
    use std::sync::atomic::{AtomicBool, Ordering};

    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Queen",
        |s: &NQueensSolution| s.queens.len(),
        "row",
        |s, i, _| s.queens[i].row.map(|row| row as usize),
        |s, i, _, row| s.queens[i].row = row.map(|row| row as i64),
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0],
        },
        false,
    );
    let model: crate::RuntimeModel<NQueensSolution, usize, Meter, Meter> =
        crate::RuntimeModel::new(vec![crate::VariableSlot::Scalar(slot)]);
    for construction_heuristic_type in [
        ConstructionHeuristicType::FirstFit,
        ConstructionHeuristicType::CheapestInsertion,
    ] {
        let config = ConstructionHeuristicConfig {
            construction_heuristic_type,
            ..Default::default()
        };
        for cancel in [false, true] {
            let flag = AtomicBool::new(false);
            let mut scope = SolverScope::new_with_callback(
                crate::test_utils::create_simple_nqueens_director(1),
                |progress: SolverProgressRef<'_, NQueensSolution>| {
                    if cancel && progress.kind == SolverProgressKind::Progress {
                        flag.store(true, Ordering::SeqCst);
                    }
                },
                Some(&flag),
                None,
            );
            scope.start_solving();
            scope.calculate_score();
            let before = scope.stats().score_calculations();
            scope.inphase_move_count_limit = Some(1);
            scope.inphase_score_calc_count_limit = Some(before + 1);
            let ran = solve_global_runtime_slot_scan(
                &config,
                model.providers(),
                vec![],
                vec![ScalarOrMixedSlotOrder::Scalar {
                    construction_slot_index: 0,
                }],
                &mut scope,
            );
            let committed = u64::from(!cancel);
            assert_eq!(ran, !cancel);
            assert_eq!(scope.stats().moves_evaluated(), 1);
            assert_eq!(scope.stats().score_calculations() - before, 1);
            assert_eq!(scope.stats().moves_accepted(), committed);
            assert_eq!(scope.stats().moves_applied(), committed);
            assert_eq!(
                scope.working_solution().queens[0].row,
                (!cancel).then_some(0)
            );
            let reason = if cancel {
                SolverTerminalReason::Cancelled
            } else {
                SolverTerminalReason::TerminatedByConfig
            };
            assert_eq!(scope.terminal_reason(), reason);
        }
    }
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
