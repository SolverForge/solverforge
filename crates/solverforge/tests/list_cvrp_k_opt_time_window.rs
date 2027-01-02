//! Stock CVRP k-opt moves reject reversals that break a time window.

use solverforge::{SolverEvent, SolverManager};

#[path = "list_cvrp_k_opt_time_window/domain/mod.rs"]
mod domain;

use domain::{build_plan, Plan};

#[test]
fn stock_cvrp_list_k_opt_rejects_time_window_breaking_reversal() {
    let completed = solve(build_plan());
    assert_eq!(completed.routes[0].visits, [1, 3, 2, 4]);
}

#[test]
fn reversal_delay_beyond_waiting_slack_reaches_the_last_visit() {
    // Reversing [2, 1] reaches 3 at 20 or 21 instead of 0. Service at 3
    // starts no earlier than 20; the final visit must finish by 26.
    for (travel_1_to_2, expected) in [(10, [1, 2, 3, 4]), (11, [2, 1, 3, 4])] {
        let mut plan = build_plan();
        plan.routes[0].visits = vec![2, 1, 3, 4];
        let data = std::sync::Arc::get_mut(&mut plan.shared).unwrap();
        data.time_windows[3] = (20, 100);
        data.time_windows[4] = (0, 26);
        data.service_durations[3] = 2;
        data.service_durations[4] = 1;
        let times = &mut data.metric.travel_times;
        times[1][2] = travel_1_to_2;
        times[3][4] = 3;
        // Keep 3 → 4 as the only feasible suffix in both cases.
        times[0][3] = 101;
        times[0][4] = 101;
        times[1][4] = 101;
        times[2][4] = 101;

        let completed = solve(plan);
        assert_eq!(completed.routes[0].visits, expected, "1→2: {travel_1_to_2}");
    }
}

fn solve(plan: Plan) -> Plan {
    static MANAGER: SolverManager<Plan> = SolverManager::new();
    let (job_id, mut receiver) = MANAGER.solve(plan).expect("solve should start");

    let completed = loop {
        match receiver
            .blocking_recv()
            .expect("event stream should reach a terminal event")
        {
            SolverEvent::Completed { solution, .. } => break solution,
            SolverEvent::Failed { error, .. } => panic!("solve unexpectedly failed: {error}"),
            SolverEvent::Cancelled { metadata } => {
                panic!(
                    "solve was unexpectedly cancelled: {:?}",
                    metadata.terminal_reason
                )
            }
            SolverEvent::BestSolution { .. }
            | SolverEvent::Progress { .. }
            | SolverEvent::PauseRequested { .. }
            | SolverEvent::Paused { .. }
            | SolverEvent::Resumed { .. } => {}
        }
    };

    MANAGER
        .delete(job_id)
        .expect("completed job should delete cleanly");

    completed
}
