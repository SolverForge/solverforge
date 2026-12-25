//! `first_fit` on list variables compares allowed owners instead of taking
//! the first one.
//!
//! A route holds at most `capacity` stops; every stop past the limit costs
//! one hard point, and in [`CapacityPlan`] every unrouted stop costs one
//! hard point too. The fixtures assert the completed construction score and
//! the route distribution so an owner choice is visible in both.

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
    // Without the unrouted-stop cost, inserting into a full route makes the
    // score worse while the empty state looks best, so only a comparison
    // between owners finds the free capacity.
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
fn first_fit_distributes_the_unavoidable_excess_evenly() {
    // 30 stops, two routes of 12: six stops must sit past a limit. The old
    // first-owner choice put all 30 on route 0 and scored -18 hard.
    let (job_id, mut receiver) = MANAGER
        .solve(CapacityPlan::new(30, 2, 12, false, false))
        .expect("solve starts");
    let solution = loop {
        match receiver.blocking_recv().expect("event stream stays open") {
            SolverEvent::Completed { solution, .. } => break solution,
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
    // No capacity cost at all: the first owner ties with every other one,
    // and the earliest owner wins.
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
