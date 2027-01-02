use super::*;
use crate::stats::choice::Trial;

const PAIRS: usize = 48;
const STEPS: usize = PAIRS + 1;

// Starting a pair closes it to both providers. Even after all pairs move,
// worker zero has more shifts than either alternative, so moving a second
// shift always removes more clashes than taking the single cheap gain.
fn next_pair(plan: &Shifts) -> Option<usize> {
    (0..2 * PAIRS)
        .step_by(2)
        .find(|&row| plan.workers[row] == Some(0))
}

fn cheap(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    let Some(row) = next_pair(plan) else {
        // One downhill step separates the final working roster from the best.
        return vec![RepairCandidate::new("back", vec![worker.set(0, Some(0))])];
    };
    vec![RepairCandidate::new(
        "single",
        vec![worker.set(row, Some(1))],
    )]
}

fn joint(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    let Some(row) = next_pair(plan) else {
        return vec![];
    };
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    [(1, 2), (2, 1), (1, 1), (2, 2)]
        .into_iter()
        .map(|(a, b)| {
            RepairCandidate::new(
                "pair",
                vec![worker.set(row, Some(a)), worker.set(row + 1, Some(b))],
            )
        })
        .collect()
}

fn committed_origins(policy: SearchPolicy) -> Vec<usize> {
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    cfg.search_policy = Some(policy);
    cfg.move_thread_count = MoveThreadCount::None;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.termination.as_mut().unwrap().step_count_limit = Some(STEPS as u64);
    phase.acceptor = Some(AcceptorConfig::StepCountingHillClimbing(Default::default()));
    let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut phase.move_selector else {
        unreachable!()
    };
    union.selectors = vec![branch("cheap"), branch("joint")];
    let context = with_repairs(vec![
        ConflictRepair::new("cheap", cheap),
        ConflictRepair::new("joint", joint),
    ]);
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 200])).with_seed(7);
    enable_trace(&mut scope, 1024);
    scope.start_solving();
    runner.solve(&mut scope);

    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    let report = &trace.choices[0];
    assert_eq!(report.commits, STEPS as u64);
    assert_eq!(report.updates.is_empty(), policy == SearchPolicy::Static);
    // FirstAccepted retains exactly one winner per step. Check its origin
    // against both the committed counters and the actual pair assignments.
    let origins: Vec<_> = report
        .consumed
        .iter()
        .filter(|t| t.0 == 2 && t.3 && matches!(t.4, Trial::Retain(_)))
        .map(|t| t.1)
        .collect();
    assert_eq!(origins.len(), STEPS);
    // An exhausted sibling shares the trial disposition but did not yield.
    assert!(trace
        .pulls
        .iter()
        .filter(|p| p
            .dispositions
            .contains(&crate::CandidateTraceDisposition::Applied))
        .map(|p| p.selector_index.unwrap())
        .eq(origins.iter().copied()));
    assert_eq!(origins[PAIRS], 0);
    for (lane, counts) in report.nodes[2].iter().enumerate() {
        let wins = origins[..PAIRS].iter().filter(|&&id| id == lane).count();
        assert!(wins > 0);
        assert_eq!(counts.committed, wins as u64 + u64::from(lane == 0));
        assert_eq!(counts.direct_gain, 4 * wins as u128);
        assert_eq!(counts.work.probes, [wins + 1, 4 * wins][lane] as u128);
    }
    let best = scope.best_solution().unwrap();
    for (pair, &lane) in best.workers.chunks_exact(2).zip(&origins[..PAIRS]) {
        assert_eq!(pair, [Some(1), Some(if lane == 0 { 0 } else { 2 })]);
    }
    let last = scope.working_solution();
    assert_eq!(last.workers[0], Some(0));
    assert_eq!(last.workers[1..], best.workers[1..]);
    assert_eq!(scope.best_score(), Some(&hard_score(best)));
    assert!(hard_score(best) > hard_score(last));
    origins
}

#[test]
fn cheap_gain_trap_changes_committed_origins_and_preserves_the_best() {
    let fixed = committed_origins(SearchPolicy::Static);
    let adaptive = committed_origins(SearchPolicy::Adaptive);
    assert_ne!(fixed, adaptive);
}
