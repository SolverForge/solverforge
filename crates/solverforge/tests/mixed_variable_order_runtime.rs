//! Generic construction orders a list variable before a scalar variable on the
//! same entity.

#[path = "mixed_variable_order_runtime/mod.rs"]
mod domain;

pub use domain::{Plan, Route, Visit};

use solverforge::{SolverEvent, SolverLifecycleState, SolverManager};

fn seeded_plan() -> Plan {
    Plan {
        solver_toml: include_str!("fixtures/mixed_variable_order_runtime_solver.toml").into(),
        routes: vec![Route {
            id: 0,
            visits: Vec::new(),
            first_visit: None,
        }],
        visits: vec![Visit { id: 0 }],
        score: None,
    }
}

#[test]
fn generic_construction_orders_list_variable_before_scalar_variable() {
    static MANAGER: SolverManager<Plan> = SolverManager::new();

    let descriptor = Plan::descriptor();
    let route_descriptor = descriptor
        .find_entity_descriptor("Route")
        .expect("route descriptor should exist");
    let visits_order = route_descriptor
        .variable_descriptors
        .iter()
        .position(|variable| variable.name == "visits")
        .expect("list variable descriptor should exist");
    let first_visit_order = route_descriptor
        .variable_descriptors
        .iter()
        .position(|variable| variable.name == "first_visit")
        .expect("scalar variable descriptor should exist");
    assert!(visits_order < first_visit_order);

    let (job_id, mut receiver) = MANAGER.solve(seeded_plan()).expect("job should start");
    let mut completed = None;

    while let Some(event) = receiver.blocking_recv() {
        match event {
            SolverEvent::Completed { metadata, solution } => {
                assert_eq!(metadata.lifecycle_state, SolverLifecycleState::Completed);
                completed = Some(solution);
                break;
            }
            SolverEvent::Failed { error, .. } => {
                panic!("mixed construction solve failed: {error}");
            }
            _ => {}
        }
    }

    let solution = completed.expect("expected completed solve");
    assert_eq!(solution.routes[0].visits, vec![0]);
    assert_eq!(
        solution.routes[0].first_visit,
        Some(0),
        "scalar entity-field value range should see the list mutation before it is constructed"
    );

    MANAGER.delete(job_id).expect("delete completed job");
}

#[test]
fn mixed_targets_do_not_share_state() {
    static MANAGER: SolverManager<Plan> = SolverManager::new();
    let mut baseline = None;
    for workers in [r#""none""#, "{ count = 2 }"] {
        let mut plan = seeded_plan();
        plan.visits = (0..16).map(|id| Visit { id }).collect();
        plan.routes[0].visits = (0..16).collect();
        plan.solver_toml = format!(
            r#"
random_seed = 7
move_thread_count = {workers}
search_policy = "adaptive"
[candidate_trace]
max_entries = 4096
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 1
[phases.acceptor]
type = "hill_climbing"
[phases.forager]
type = "best_score"
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "union_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors]]
type = "union_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "change_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "swap_move_selector"
"#
        );
        let (id, mut rx) = MANAGER.solve(plan).unwrap();
        let solution = loop {
            match rx.blocking_recv().unwrap() {
                SolverEvent::Completed { solution, .. } => break solution,
                SolverEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        };
        let trace = MANAGER
            .get_telemetry_detail(id)
            .unwrap()
            .candidate_trace
            .unwrap();
        MANAGER.delete(id).unwrap();
        assert!(!trace.truncated);
        let lanes: Vec<_> = trace
            .search_choices()
            .filter(|row| row.final_share.is_some())
            .map(|r| (r.node, r.lane, r.commits, r.new_bests, r.final_share))
            .collect();
        let applied: Vec<_> = trace
            .pulls
            .iter()
            .filter(|p| {
                p.dispositions
                    .contains(&solverforge::CandidateTraceDisposition::Applied)
            })
            .map(|p| p.identity.clone())
            .collect();
        use solverforge::{
            CandidateTraceCoordinate::Unsigned, CandidateTraceIdentity::Operation, HardSoftScore,
        };
        let [Some(Operation(edit))] = applied.as_slice() else {
            panic!("expected one applied scalar change: {applied:?}")
        };
        assert_eq!(edit.operation, "scalar_change");
        assert_eq!(edit.variable_name.as_deref(), Some("first_visit"));
        assert_eq!(edit.components, [Unsigned(0), Unsigned(4)]);
        assert_eq!(solution.routes[0].first_visit, Some(4));
        assert_eq!(solution.routes[0].visits, (0..16).collect::<Vec<_>>());
        assert_eq!(solution.score, Some(HardSoftScore::of(0, 0)));
        // Both children have lanes 0 and 1 on the same descriptor. Only the
        // scalar change restores feasibility. Its parent prefers lane 1, the
        // scalar child prefers lane 0 and list shares must remain equal.
        assert_eq!(lanes.len(), 6);
        assert_eq!(
            &lanes[..2],
            &[(2, 0, 0, 0, Some((1, 2))), (2, 1, 0, 0, Some((1, 2)))]
        );
        let [(5, 0, 1, 1, Some((change, total))), (5, 1, 0, 0, Some((swap, sum)))] = lanes[2..4]
        else {
            panic!("wrong scalar choice: {lanes:?}")
        };
        assert!(change > swap);
        assert_eq!(total, sum);
        assert_eq!(u128::from(change) + u128::from(swap), total);
        assert_eq!(
            &lanes[4..],
            &[(6, 0, 0, 0, Some((1, 5))), (6, 1, 1, 1, Some((4, 5)))]
        );
        assert_eq!(baseline.get_or_insert_with(|| lanes.clone()), &lanes);
    }
}
