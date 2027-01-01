//! Global scalar/list construction must transfer the declared payloads.
use super::*;
use crate::builder::{ScalarVariableSlot, ValueSource, VariableSlot};
use crate::phase::construction::{
    FrozenRuntimeListConstructionSlot, FrozenScalarOrMixedConstruction, ScalarConstructionSchedule,
    ScalarOrMixedSlotOrder,
};
use crate::scope::SolverScope;
use crate::stats::{
    CandidateTraceDisposition, CandidateTraceExecutionPolicy, CandidateTraceHeader,
    CandidateTraceIdentity, CandidateTracePhasePlan,
};
use solverforge_config::{ConstructionHeuristicConfig, ConstructionHeuristicType};
use solverforge_core::domain::SolutionDescriptor;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

#[test]
fn mixed_construction_transfers_original_payloads_without_cloning() {
    let _guard = SOURCE_KEY_TEST_LOCK.lock().expect("source-key test lock");
    for heuristic in [
        ConstructionHeuristicType::FirstFit,
        ConstructionHeuristicType::CheapestInsertion,
    ] {
        FROZEN_CLONES.store(0, Ordering::SeqCst);
        DECLARATION_CALLS.store(0, Ordering::SeqCst);
        let scalar = VariableSlot::Scalar(ScalarVariableSlot::new(
            1,
            0,
            "Task",
            |_| 1,
            "worker",
            |plan: &KeyedPlan, _, _| plan.elements.first().map(|v| v.key),
            |plan, _, _, value| {
                plan.elements.clear();
                plan.elements.extend(value.map(KeyedPayload::new));
            },
            ValueSource::EntitySlice {
                values_for_entity: |_, _, _| &[7],
            },
            false,
        ));
        let list = keyed_variable();
        let binding = crate::builder::context::CompiledListSlot::from_static(&list, 0, 0, 0);
        let model = crate::RuntimeModel::new(vec![VariableSlot::List(list), scalar]);
        let slot = binding.bind(model.providers());
        let mut plan = KeyedPlan {
            score: None,
            elements: vec![KeyedPayload::new(101), KeyedPayload::new(202)],
            routes: vec![vec![], vec![]],
        };
        let (mut source, unassigned) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
        // Reuse the now inaccessible declaration storage for the scalar assignment.
        plan.elements.clear();
        let descriptor = SolutionDescriptor::new("KeyedPlan", TypeId::of::<KeyedPlan>());
        let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
        let mut scope = SolverScope::new(director);
        scope.enable_candidate_trace(
            CandidateTraceHeader::new(
                String::new(),
                CandidateTraceExecutionPolicy::known(
                    "test",
                    std::iter::empty::<(String, String)>(),
                ),
                CandidateTracePhasePlan::opaque("mixed"),
                None,
            ),
            16,
        );
        scope.start_solving();
        let config = ConstructionHeuristicConfig {
            construction_heuristic_type: heuristic,
            ..Default::default()
        };
        let phase = FrozenScalarOrMixedConstruction::new(
            ScalarConstructionSchedule::GlobalRuntimeSlotScan,
            &config,
            model.providers(),
            vec![FrozenRuntimeListConstructionSlot {
                slot,
                source_index: &mut source,
                unassigned,
            }],
            vec![
                ScalarOrMixedSlotOrder::List {
                    list_index: 0,
                    construction_slot_index: 0,
                },
                ScalarOrMixedSlotOrder::Scalar {
                    construction_slot_index: 1,
                },
            ],
        );
        assert!(phase.solve(&mut scope));
        let plan = scope.working_solution();
        assert_eq!(plan.elements[0].key, 7);
        assert_eq!(
            plan.routes[0].iter().map(|v| v.key).collect::<Vec<_>>(),
            [202, 101]
        );
        assert!(plan.routes[1].is_empty());
        assert!(plan.routes[0].iter().all(|v| v.frozen));
        assert_eq!(FROZEN_CLONES.load(Ordering::SeqCst), 0);
        assert_eq!(DECLARATION_CALLS.load(Ordering::SeqCst), 2);
        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        let applied = trace
            .pulls
            .iter()
            .filter(|pull| {
                pull.dispositions
                    .contains(&CandidateTraceDisposition::Applied)
            })
            .map(|pull| pull.identity.as_ref())
            .collect::<Vec<_>>();
        assert_eq!(
            applied,
            [
                Some(&CandidateTraceIdentity::logical_move(
                    0,
                    "visits",
                    "list_insertion",
                    [0usize, 0, 0]
                )),
                Some(&CandidateTraceIdentity::logical_move(
                    0,
                    "visits",
                    "list_insertion",
                    [1usize, 0, 0]
                )),
                None
            ]
        );
        assert_eq!(
            trace.total_pulls,
            if heuristic == ConstructionHeuristicType::FirstFit {
                3
            } else {
                10
            }
        );
    }
}

#[test]
fn global_list_scan_stops_inside_the_first_owner_and_reuses_the_trial_score() {
    let _guard = SOURCE_KEY_TEST_LOCK.lock().expect("source-key test lock");
    let list = keyed_variable();
    let binding = crate::builder::context::CompiledListSlot::from_static(&list, 0, 0, 0);
    let model = crate::RuntimeModel::new(vec![VariableSlot::List(list)]);
    let config = ConstructionHeuristicConfig {
        construction_heuristic_type: ConstructionHeuristicType::CheapestInsertion,
        ..Default::default()
    };
    for score_limit in [true, false] {
        let slot = binding.bind(model.providers());
        let plan = KeyedPlan {
            score: None,
            elements: (1..=4).map(KeyedPayload::new).collect(),
            routes: vec![vec![KeyedPayload::new(1), KeyedPayload::new(2)], vec![]],
        };
        let (mut source, unassigned) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
        let descriptor = SolutionDescriptor::new("KeyedPlan", TypeId::of::<KeyedPlan>());
        let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.routes.len());
        let mut scope = SolverScope::new(director);
        scope.start_solving();
        scope.calculate_score();
        let before = scope.stats().score_calculations();
        if score_limit {
            scope.inphase_score_calc_count_limit = Some(before + 2);
        } else {
            scope.inphase_move_count_limit = Some(2);
        }
        let phase = FrozenScalarOrMixedConstruction::new(
            ScalarConstructionSchedule::GlobalRuntimeSlotScan,
            &config,
            model.providers(),
            vec![FrozenRuntimeListConstructionSlot {
                slot,
                source_index: &mut source,
                unassigned,
            }],
            vec![ScalarOrMixedSlotOrder::List {
                list_index: 0,
                construction_slot_index: 0,
            }],
        );
        assert!(phase.solve(&mut scope));
        assert_eq!(scope.stats().moves_evaluated(), 2);
        assert_eq!(scope.stats().score_calculations() - before, 2);
        assert_eq!(scope.stats().moves_applied(), 1);
        let routes = &scope.working_solution().routes;
        assert!(routes[0].iter().map(|v| v.key).eq([3, 1, 2]));
        assert!(routes[1].is_empty());
    }
}
