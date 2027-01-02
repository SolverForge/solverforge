use super::{director, initial_plan, run, ListPlan};
use crate::scope::SolverScope;
use crate::stats::choice::{TurnTrace, TURN_TRACE};
use crate::stats::{CandidateTraceDisposition, CandidateTraceIdentity, CandidateTraceTelemetry};
use solverforge_config::MoveThreadCount;
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

fn plan() -> ListPlan {
    let mut plan = initial_plan();
    plan.elements = (0..32).collect();
    plan.routes = vec![(0..16).collect(), (16..32).collect()];
    plan
}

fn winners(trace: &CandidateTraceTelemetry) -> Vec<&CandidateTraceIdentity> {
    trace
        .pulls
        .iter()
        .filter(|p| p.dispositions.contains(&CandidateTraceDisposition::Applied))
        .map(|p| p.identity.as_ref().expect("compiled list identity"))
        .collect()
}

#[test]
fn compiled_new_best_resumes_live_families_immediately_after_two_dry_windows() {
    let flat = || SolverScope::new(director(plan())).with_seed(7);
    let mut control = flat();
    let dry = run(&mut control, false, MoveThreadCount::None, 256);
    // Every winner crosses a leaf and its union. Count only the multi-lane node.
    let union = dry.search_choices().find(|r| r.lane > 0).unwrap().node;
    let lanes: Vec<_> = dry.search_choices().filter(|r| r.node == union).collect();
    assert_eq!(lanes.iter().map(|r| r.commits).sum::<u64>(), 256);
    assert!(lanes.len() > 1);
    assert!(lanes.iter().all(|r| r.context_changes == 1));
    let ordinary: u64 = lanes.iter().map(|r| r.commits - r.plateau_commits).sum();
    let dry_moves = winners(&dry);
    assert_eq!(dry_moves.len(), 256);

    // Replay the first escape turn with a real, time-independent reward for
    // its changed route. The control keeps the same turn but earns nothing.
    let mut before = flat();
    let progress = run(&mut before, false, MoveThreadCount::None, ordinary);
    let attempts: u64 = progress
        .search_choices()
        .filter(|r| r.node == union)
        .map(|r| r.attempts)
        .sum();
    assert!(attempts >= 2 * 8 * lanes.len() as u64);
    let mut after = flat();
    let win = ordinary + 1;
    let prefix = run(&mut after, false, MoveThreadCount::None, win);
    let target = after
        .working_solution()
        .routes
        .iter()
        .zip(&before.working_solution().routes)
        .filter(|(new, old)| new != old)
        .map(|(new, _)| new)
        .max_by_key(|route| route.len())
        .expect("escape changes a route");
    let reward = IncrementalUniConstraint::new(
        ConstraintRef::new("", "target route"),
        ImpactType::Reward,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, route: &Vec<usize>| route == target,
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let scored = ScoreDirector::with_descriptor(
        plan(),
        (reward,),
        super::super::super::support::descriptor(),
        |p, index| usize::from(index == 0) * p.routes.len(),
    );
    let mut recovered = SolverScope::new(scored).with_seed(7);
    let end = win + 5 * lanes.len() as u64;
    TURN_TRACE.set(Some(TurnTrace::default()));
    let trace = run(&mut recovered, false, MoveThreadCount::None, end);
    let turns = TURN_TRACE.take().unwrap();
    let moves = winners(&trace);
    assert_eq!(moves.len(), end as usize);
    assert_eq!(moves[..win as usize], dry_moves[..win as usize]);
    let start = win as usize;
    let stop = start + lanes.len();
    assert_ne!(moves[start..stop], dry_moves[start..stop]);
    let rows: Vec<_> = trace.search_choices().filter(|r| r.node == union).collect();
    assert_eq!(rows.iter().map(|r| r.new_bests).sum::<u64>(), 1);
    assert_eq!(rows.iter().map(|r| r.plateau_commits).sum::<u64>(), 1);
    assert!(rows.iter().all(|r| r.context_changes == 2));
    // Neither context has a policy on its first opening. The next restart
    // must carry age from progress rather than the single escape turn.
    let resumed = &turns.debts[ordinary as usize - 1];
    assert!(resumed.iter().any(|&(_, age, _)| age > 1));
    assert_eq!(
        prefix.search_choices().filter(|r| r.node == union).count(),
        rows.len()
    );
    for (prior, current) in prefix
        .search_choices()
        .filter(|r| r.node == union)
        .zip(&rows)
    {
        if prior.commits > 0 {
            assert!(current.commits > prior.commits, "starved lane {prior:?}");
        }
    }
}
