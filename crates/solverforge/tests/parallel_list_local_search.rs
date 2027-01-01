//! Parallel list local search keeps the trajectory and list shadows identical
//! across thread counts.

use solverforge::{
    AppliedMoveTelemetry, CandidateTraceDisposition, SolverEvent, SolverManager, SolverTelemetry,
    SolverTerminalReason,
};

#[path = "parallel_list_local_search/domain/mod.rs"]
mod domain;

use domain::{Route, RoutePlan, Visit};

fn seeded_plan(move_threads: usize) -> RoutePlan {
    let routes = (0..3)
        .map(|id| Route {
            id,
            occupancy_cost: 0,
            visits: Vec::new(),
        })
        .collect();
    let visits = (0..18)
        .map(|id| Visit {
            id,
            demand: (id as i64 * 5 + 2) % 9,
            route: None,
            index: None,
            previous: None,
            next: None,
        })
        .collect();
    RoutePlan {
        routes,
        visits,
        score: None,
        move_threads,
        repair_only: false,
        repair_depth: 0,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ConsumedChoice {
    node: usize,
    lane: usize,
    attempts: u64,
    commits: u64,
    work: solverforge::SearchChoiceWork,
    share: (u64, u128),
}

struct Run {
    plan: RoutePlan,
    telemetry: SolverTelemetry,
    consumed_pulls: Vec<String>,
    repairs: Vec<(u64, solverforge::CandidateTraceIdentity)>,
    shares: Vec<ConsumedChoice>,
    first_cutoff: Option<u64>,
    best_routes: Vec<Vec<Vec<usize>>>,
}

fn solve(manager: &'static SolverManager<RoutePlan>, move_threads: usize) -> Run {
    run_plan(manager, seeded_plan(move_threads))
}

fn run_plan(manager: &'static SolverManager<RoutePlan>, plan: RoutePlan) -> Run {
    let paired = plan.repair_depth > 0;
    // Explicit evaluator counts are capped by the submitting Rayon pool.
    // Wait for events outside it so even a one-thread pool can run the job.
    let pool = (paired && plan.move_threads > 1).then(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(plan.move_threads)
            .build()
            .unwrap()
    });
    let submit = || manager.solve(plan).expect("job should start");
    let (job_id, mut receiver) = match &pool {
        Some(pool) => pool.install(submit),
        None => submit(),
    };
    let mut best_routes = Vec::new();
    let mut completed = None;
    while let Some(event) = receiver.blocking_recv() {
        match event {
            SolverEvent::BestSolution { solution, .. } => {
                if paired {
                    best_routes.push(solution.routes.into_iter().map(|r| r.visits).collect());
                }
            }
            SolverEvent::Progress { .. } => {}
            SolverEvent::Completed { metadata, solution } => {
                assert_eq!(
                    metadata.terminal_reason,
                    Some(SolverTerminalReason::Completed)
                );
                completed = Some((solution, metadata.telemetry));
                break;
            }
            SolverEvent::Failed { error, .. } => panic!("the solve failed: {error}"),
            other => panic!("unexpected event: {other:?}"),
        }
    }
    let (plan, telemetry) = completed.expect("expected a completed solution");
    let trace = manager
        .get_telemetry_detail(job_id)
        .expect("completed job keeps its telemetry detail")
        .candidate_trace
        .expect("the fixture enables the candidate trace");
    assert!(
        !trace.truncated,
        "the trace cap must cover the whole solve: {} pulls",
        trace.total_pulls
    );
    // Speculative pulls are the only legitimate difference between thread
    // counts: every candidate the coordinator consumed, and what it decided
    // about it, must match the sequential run in order.
    let mut first_cutoff = None;
    let consumed_pulls = trace
        .pulls
        .iter()
        .filter(|pull| {
            let discarded = pull
                .dispositions
                .contains(&CandidateTraceDisposition::DiscardedSpeculative);
            if paired && discarded {
                // Preview-relative Cartesian opens must wait for ordered demand.
                assert!(matches!(
                    &pull.identity,
                    Some(solverforge::CandidateTraceIdentity::Operation(_))
                ));
                first_cutoff.get_or_insert(pull.step_index);
            }
            !discarded
        })
        .map(|pull| {
            format!(
                "{}:{}:{:?}:{:?}",
                pull.phase_index, pull.step_index, pull.identity, pull.dispositions
            )
        })
        .collect();
    let repairs = trace
        .pulls
        .iter()
        .filter_map(|pull| {
            use solverforge::CandidateTraceIdentity::{Composite, Operation};
            let Composite(pair) = pull.identity.as_ref()? else {
                return None;
            };
            let mut last = pair.children.last()?;
            while let Composite(child) = last {
                last = child.children.last()?;
            }
            let right @ Operation(op) = last else {
                return None;
            };
            (op.operation == "list_ruin"
                && pull
                    .dispositions
                    .contains(&CandidateTraceDisposition::Applied))
            .then(|| (pull.step_index, right.clone()))
        })
        .collect();
    let shares = trace
        .search_choices()
        .filter_map(|row| {
            Some(ConsumedChoice {
                node: row.node,
                lane: row.lane,
                attempts: row.attempts,
                commits: row.commits,
                work: row.work,
                share: row.final_share?,
            })
        })
        .collect();
    manager.delete(job_id).expect("delete completed job");
    Run {
        plan,
        telemetry,
        consumed_pulls,
        repairs,
        shares,
        first_cutoff,
        best_routes,
    }
}

fn selected_moves(trace: &[AppliedMoveTelemetry]) -> Vec<(u64, &'static str, usize, f64)> {
    trace
        .iter()
        .map(|applied| {
            (
                applied.step_index,
                applied.move_label,
                applied.selected_candidate_index,
                applied.score_after,
            )
        })
        .collect()
}

fn assert_shadows_follow_routes(plan: &RoutePlan) {
    for route in &plan.routes {
        for (position, &visit_id) in route.visits.iter().enumerate() {
            let visit = &plan.visits[visit_id];
            assert_eq!(visit.route, Some(route.id));
            assert_eq!(visit.index, Some(position));
            assert_eq!(
                visit.previous,
                position.checked_sub(1).map(|prev| route.visits[prev])
            );
            assert_eq!(visit.next, route.visits.get(position + 1).copied());
        }
    }
}

#[test]
fn list_trajectory_and_shadows_are_identical_across_thread_counts() {
    static MANAGER: SolverManager<RoutePlan> = SolverManager::new();

    let runs: Vec<_> = [1, 2, 4]
        .into_iter()
        .map(|move_threads| solve(&MANAGER, move_threads))
        .collect();
    let baseline = &runs[0];
    assert!(baseline.telemetry.moves_applied > 0);
    assert!(!baseline.consumed_pulls.is_empty());
    assert_shadows_follow_routes(&baseline.plan);

    for run in &runs[1..] {
        assert_eq!(
            selected_moves(&run.telemetry.applied_move_trace),
            selected_moves(&baseline.telemetry.applied_move_trace)
        );
        assert_eq!(run.consumed_pulls, baseline.consumed_pulls);
        let routes: Vec<_> = run.plan.routes.iter().map(|route| &route.visits).collect();
        let baseline_routes: Vec<_> = baseline
            .plan
            .routes
            .iter()
            .map(|route| &route.visits)
            .collect();
        assert_eq!(routes, baseline_routes);
        assert_eq!(run.plan.score, baseline.plan.score);
        assert_shadows_follow_routes(&run.plan);
    }
}

#[test]
fn incremental_score_tracks_list_shadows_read_by_element_streams() {
    static MANAGER: SolverManager<RoutePlan> = SolverManager::new();

    for move_threads in [1, 2] {
        let run = solve(&MANAGER, move_threads);
        assert_shadows_follow_routes(&run.plan);
        // Every visit is routed, so the shadow-reading hard term is zero.
        assert_eq!(
            run.plan.score.map(|score| score.hard()),
            Some(0),
            "move_threads = {move_threads}"
        );
        assert_eq!(
            run.plan.score,
            Some(solverforge::analyze(&run.plan).score),
            "move_threads = {move_threads}"
        );
    }
}
#[test]
fn repair_worker_and_coordinator_agree_after_multiple_windows() {
    static MANAGER: SolverManager<RoutePlan> = SolverManager::new();
    let runs = [1, 2, 4].map(|threads| {
        let mut plan = seeded_plan(threads);
        plan.repair_only = true;
        let run = run_plan(&MANAGER, plan);
        assert_shadows_follow_routes(&run.plan);
        assert_eq!(run.plan.score, Some(solverforge::analyze(&run.plan).score));
        assert!(run
            .telemetry
            .applied_move_trace
            .iter()
            .any(|m| m.move_label == "runtime_list_ruin"));
        run
    });
    for run in &runs[1..] {
        assert_eq!(run.consumed_pulls, runs[0].consumed_pulls);
        assert_eq!(
            selected_moves(&run.telemetry.applied_move_trace),
            selected_moves(&runs[0].telemetry.applied_move_trace)
        );
        assert_eq!(run.plan.score, runs[0].plan.score);
        assert!(run.plan.routes.iter().map(|r| &r.visits).eq(runs[0]
            .plan
            .routes
            .iter()
            .map(|r| &r.visits)));
    }
}
fn paired_routes(threads: usize, cost: i64) -> RoutePlan {
    let mut plan = seeded_plan(threads);
    plan.routes.truncate(2);
    plan.visits.truncate(4);
    for (i, route) in plan.routes.iter_mut().enumerate() {
        route.occupancy_cost = cost;
        route.visits = vec![2 * i, 2 * i + 1];
    }
    plan
}

#[test]
fn last_element_unlocks_gain() {
    static MANAGER: SolverManager<RoutePlan> = SolverManager::new();
    for threads in [1, 2, 4] {
        let plan = paired_routes(threads, 1);
        for source in 0..2 {
            for index in 0..2 {
                let mut single = paired_routes(threads, 1);
                let visit = single.routes[source].visits.remove(index);
                single.routes[1 - source].visits.push(visit);
                assert!(solverforge::analyze(&single).score < solverforge::analyze(&plan).score);
            }
        }
        let run = run_plan(&MANAGER, plan);
        assert!(
            run.telemetry
                .applied_move_trace
                .iter()
                .any(|m| m.move_label == "runtime_list_eliminate" && m.score_delta > 0.0),
            "{:?}",
            run.telemetry.applied_move_trace
        );
        assert_eq!(run.plan.score.unwrap().hard(), -1);
        assert_eq!(run.plan.score, Some(solverforge::analyze(&run.plan).score));
        assert_shadows_follow_routes(&run.plan);
    }
}

#[test]
fn more_owners_can_score_better() {
    static MANAGER: SolverManager<RoutePlan> = SolverManager::new();
    let run = run_plan(&MANAGER, paired_routes(2, -1));
    assert!(run.plan.routes.iter().all(|route| route.visits.len() == 2));
    assert_eq!(run.plan.score.unwrap().hard(), 0);
}
#[test]
fn adaptive_cartesian_right_ruin_preserves_the_next_recipe_and_commit() {
    for depth in [1, 2, 3] {
        assert_repair_trajectory(depth);
    }
}

fn assert_repair_trajectory(depth: usize) {
    static MANAGER: SolverManager<RoutePlan> = SolverManager::new();
    let runs = [1, 2, 4].map(|threads| {
        let mut plan = seeded_plan(threads);
        plan.repair_depth = depth;
        let run = run_plan(&MANAGER, plan);
        assert_shadows_follow_routes(&run.plan);
        assert_eq!(run.plan.score, Some(solverforge::analyze(&run.plan).score));
        assert_eq!(run.shares.len(), 2);
        let pair = &run.shares[1];
        assert!(
            pair.work.probes > 0 && pair.work.scores > pair.work.undos,
            "{pair:?}"
        );
        assert!(
            run.repairs
                .windows(2)
                .any(|p| p[0].0 < p[1].0 && p[0].1 != p[1].1),
            "{:?}",
            run.repairs
        );
        run
    });
    assert_eq!(runs[0].first_cutoff, None);
    assert!(!runs[0].best_routes.is_empty());
    for run in &runs[1..] {
        // Require an actual first-accepted cutoff, then a later seeded repair.
        // The recipe identifies removal positions, not reinsertion destinations.
        let cutoff = run.first_cutoff.expect("expected a speculative suffix");
        assert!(
            run.repairs.iter().any(|(step, _)| *step > cutoff),
            "depth {depth}: no repair after cutoff at step {cutoff}"
        );
        assert_eq!(run.best_routes, runs[0].best_routes);
        assert_eq!(run.repairs, runs[0].repairs);
        assert_eq!(run.shares, runs[0].shares);
        assert_eq!(run.consumed_pulls, runs[0].consumed_pulls);
        assert_eq!(
            selected_moves(&run.telemetry.applied_move_trace),
            selected_moves(&runs[0].telemetry.applied_move_trace)
        );
        assert!(run.plan.routes.iter().map(|r| &r.visits).eq(runs[0]
            .plan
            .routes
            .iter()
            .map(|r| &r.visits)));
    }
}
