//! List construction with score-only limits, declared capacities and fixed owners.
use solverforge::prelude::*;
use solverforge::{SolverEvent, SolverManager};

#[path = "list_first_fit/domain/mod.rs"]
mod domain;

#[path = "list_first_fit/bare/mod.rs"]
mod bare;

use bare::BarePlan;
use domain::CapacityPlan;

/// Construction only, fully asserted: the phase must place every stop and
/// every incremental score is checked against a fresh calculation.
pub(crate) const FIRST_FIT_TOML: &str = r#"
environment_mode = "full_assert"
random_seed = 1

[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "first_fit"
"#;

static MANAGER: SolverManager<CapacityPlan> = SolverManager::new();
static BARE_MANAGER: SolverManager<BarePlan> = SolverManager::new();

#[test]
fn first_fit_spreads_stops_across_routes_at_capacity() {
    // 500 stops, 50 routes of 12: capacity 600 covers every stop, so the
    // construction must finish at zero hard with no route over its limit.
    let (job_id, mut receiver) = MANAGER
        .solve(CapacityPlan::new(500, 50, 12, false, false))
        .expect("solve starts");
    let solution = loop {
        match receiver.blocking_recv().expect("event stream stays open") {
            SolverEvent::Completed { solution, .. } => break solution,
            SolverEvent::Failed { error, .. } => panic!("capacity spread failed: {error}"),
            SolverEvent::Cancelled { .. } => panic!("capacity spread was cancelled"),
            _ => {}
        }
    };
    MANAGER.delete(job_id).expect("the completed job deletes");
    let score = solution.score.expect("completed score");
    let lengths: Vec<usize> = solution.routes.iter().map(|r| r.visits.len()).collect();
    assert_eq!(score, HardSoftScore::ZERO);
    assert!(lengths.iter().all(|&len| len <= 12), "lengths {lengths:?}");
    assert_eq!(lengths.iter().sum::<usize>(), 500);
    let mut covered: Vec<usize> = solution
        .routes
        .iter()
        .flat_map(|route| route.visits.iter().copied())
        .collect();
    covered.sort_unstable();
    covered.dedup();
    assert_eq!(covered.len(), 500, "every stop is covered exactly once");
}

#[test]
fn first_fit_spreads_stops_even_without_an_unrouted_stop_cost() {
    let (job_id, mut receiver) = BARE_MANAGER
        .solve(BarePlan::new(500, 50, 12))
        .expect("solve starts");
    let solution = loop {
        match receiver.blocking_recv().expect("event stream stays open") {
            SolverEvent::Completed { solution, .. } => break solution,
            SolverEvent::Failed { error, .. } => panic!("bare spread failed: {error}"),
            SolverEvent::Cancelled { .. } => panic!("bare spread was cancelled"),
            _ => {}
        }
    };
    BARE_MANAGER
        .delete(job_id)
        .expect("the completed job deletes");
    let lengths: Vec<usize> = solution
        .bare_routes
        .iter()
        .map(|route| route.visits.len())
        .collect();
    assert_eq!(solution.score, Some(HardSoftScore::ZERO));
    assert!(lengths.iter().all(|&len| len <= 12), "lengths {lengths:?}");
    assert_eq!(lengths.iter().sum::<usize>(), 500);
}

#[test]
fn first_fit_places_unavoidable_excess() {
    // 30 stops, two routes of 12: six stops must sit past a limit. The old
    // first-owner choice put all 30 on route 0 and scored -18 hard.
    let (job_id, mut receiver) = MANAGER
        .solve(CapacityPlan::new(30, 2, 12, false, false))
        .expect("solve starts");
    let solution = loop {
        match receiver.blocking_recv().expect("event stream stays open") {
            SolverEvent::Completed { solution, metadata } => {
                // Once both routes are full the alternate ties and we must
                // replay the first insertion without spending another score.
                let t = metadata.telemetry;
                assert!(t.moves_evaluated > t.moves_applied + 1);
                assert_eq!(t.score_calculations, t.moves_evaluated + 2);
                break solution;
            }
            SolverEvent::Failed { error, .. } => panic!("excess failed: {error}"),
            SolverEvent::Cancelled { .. } => panic!("excess was cancelled"),
            _ => {}
        }
    };
    MANAGER.delete(job_id).expect("the completed job deletes");
    let lengths: Vec<usize> = solution.routes.iter().map(|r| r.visits.len()).collect();
    assert_eq!(solution.score, Some(HardSoftScore::of(-6, 0)));
    assert_eq!(lengths.iter().sum::<usize>(), 30);
}

#[test]
fn first_fit_without_a_limit_stays_on_the_first_route() {
    // The first owner has room for every stop.
    let (job_id, mut receiver) = MANAGER
        .solve(CapacityPlan::new(100, 10, i64::MAX / 2, false, false))
        .expect("solve starts");
    let solution = loop {
        match receiver.blocking_recv().expect("event stream stays open") {
            SolverEvent::Completed { solution, .. } => break solution,
            SolverEvent::Failed { error, .. } => panic!("no limit failed: {error}"),
            SolverEvent::Cancelled { .. } => panic!("no limit was cancelled"),
            _ => {}
        }
    };
    MANAGER.delete(job_id).expect("the completed job deletes");
    let lengths: Vec<usize> = solution.routes.iter().map(|r| r.visits.len()).collect();
    assert_eq!(solution.score, Some(HardSoftScore::ZERO));
    assert_eq!(lengths[0], 100);
    assert!(lengths[1..].iter().all(|&len| len == 0));
}

#[test]
fn first_fit_respects_a_fixed_owner_past_its_capacity() {
    // Every stop is fixed to route 1: a fixed owner is the only candidate,
    // even though the route ends 18 stops past its limit.
    let (job_id, mut receiver) = MANAGER
        .solve(CapacityPlan::new(30, 3, 12, false, true))
        .expect("solve starts");
    let solution = loop {
        match receiver.blocking_recv().expect("event stream stays open") {
            SolverEvent::Completed { solution, .. } => break solution,
            SolverEvent::Failed { error, .. } => panic!("fixed owner failed: {error}"),
            SolverEvent::Cancelled { .. } => panic!("fixed owner was cancelled"),
            _ => {}
        }
    };
    MANAGER.delete(job_id).expect("the completed job deletes");
    let lengths: Vec<usize> = solution.routes.iter().map(|r| r.visits.len()).collect();
    assert_eq!(solution.score, Some(HardSoftScore::of(-18, 0)));
    assert_eq!(lengths[1], 30);
    assert_eq!(lengths[0] + lengths[2], 0);
}

#[test]
fn first_fit_keeps_a_full_prefilled_route_at_its_limit() {
    // Route 0 already holds its 12 stops: further stops must go elsewhere
    // instead of stacking onto the full route.
    let (job_id, mut receiver) = MANAGER
        .solve(CapacityPlan::new(500, 50, 12, true, false))
        .expect("solve starts");
    let solution = loop {
        match receiver.blocking_recv().expect("event stream stays open") {
            SolverEvent::Completed { solution, .. } => break solution,
            SolverEvent::Failed { error, .. } => panic!("prefilled failed: {error}"),
            SolverEvent::Cancelled { .. } => panic!("prefilled was cancelled"),
            _ => {}
        }
    };
    MANAGER.delete(job_id).expect("the completed job deletes");
    let score = solution.score.expect("completed score");
    let lengths: Vec<usize> = solution.routes.iter().map(|r| r.visits.len()).collect();
    assert_eq!(score, HardSoftScore::ZERO);
    assert_eq!(lengths[0], 12);
    assert_eq!(lengths.iter().sum::<usize>(), 500);
}

#[test]
fn first_fit_skips_multiple_full_owners_in_one_trial() {
    let mut plan = BarePlan::new(25, 4, 12);
    plan.bare_routes[0].visits = (0..12).collect();
    plan.bare_routes[1].visits = (12..24).collect();
    plan.bare_routes[2].capacity = 0;
    let (id, mut rx) = BARE_MANAGER.solve(plan).unwrap();
    loop {
        match rx.blocking_recv().unwrap() {
            SolverEvent::Completed { metadata, solution } => {
                assert_eq!(solution.score, Some(HardSoftScore::ZERO));
                assert_eq!(solution.bare_routes[3].visits, [24]);
                assert_eq!(metadata.telemetry.moves_evaluated, 1);
                break;
            }
            SolverEvent::Failed { error, .. } => panic!("{error}"),
            _ => {}
        }
    }
    BARE_MANAGER.delete(id).unwrap();
}

#[test]
fn score_only_first_fit_does_not_retry_full_routes_for_each_stop() {
    for (n, routes, full) in [(25, 3, 2), (500, 49, 41), (1000, 100, 0)] {
        let mut plan = CapacityPlan::new(n, routes, 12, false, false);
        for (i, route) in plan.routes.iter_mut().take(full).enumerate() {
            route.visits = (12 * i..12 * (i + 1)).collect();
        }
        let (id, mut rx) = MANAGER.solve(plan).unwrap();
        loop {
            match rx.blocking_recv().unwrap() {
                SolverEvent::Completed { metadata, solution } => {
                    assert_eq!(solution.score, Some(HardSoftScore::ZERO));
                    let placements = (n - full * 12) as u64;
                    assert_eq!(metadata.telemetry.moves_applied, placements);
                    assert_eq!(metadata.telemetry.moves_evaluated, placements + 1);
                    assert!(metadata.telemetry.score_calculations <= placements + 3);
                    break;
                }
                SolverEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        MANAGER.delete(id).unwrap();
    }
}
