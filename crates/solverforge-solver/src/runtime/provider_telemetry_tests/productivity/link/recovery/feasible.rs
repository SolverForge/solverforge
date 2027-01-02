use super::*;

// Sixteen alternating turns give the repair provider eight gains, the next
// sixteen at 3:1 give twelve. Three more land inside a partial window.
const BROKEN: usize = 8 + 12 + 3;
const STEPS: usize = 80;
const SPARE: usize = BROKEN + STEPS;

// Worker zero breaks a hard rule, one costs a soft point, two and three are
// free. A provider with nothing to fix flips the spare row between the last
// two, so every pull is one accepted edit at the same cost for both lanes.
fn fix<const POLISH: bool>(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    let find = |value| plan.workers.iter().position(|&w| w == Some(value));
    let target = match (find(0), POLISH) {
        (Some(row), false) => Some(row),
        (None, true) => find(1),
        _ => None,
    };
    let (row, value) = match target {
        Some(row) => (row, 2),
        None => (SPARE, 5 - plan.workers[SPARE].unwrap()),
    };
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    vec![RepairCandidate::new(
        "fix",
        vec![worker.set(row, Some(value))],
    )]
}

fn rules(_: &Shifts) -> impl ConstraintSet<Shifts, HardSoftScore> {
    let rules = ConstraintFactory::<Shifts, HardSoftScore>::new()
        .for_each(source(
            (|s: &Shifts| s.workers.as_slice()) as fn(&Shifts) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ))
        .penalize(|worker: &Option<usize>| {
            HardSoftScore::of(i64::from(*worker == Some(0)), i64::from(*worker == Some(1)))
        })
        .named("Rules");
    (rules,)
}

fn run(repair: usize, threads: MoveThreadCount) -> WorkReport {
    let mut cfg = change_pair(STEPS as u64);
    cfg.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.acceptor = Some(AcceptorConfig::LateAcceptance(Default::default()));
    let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut phase.move_selector else {
        unreachable!()
    };
    union.selectors = vec![branch("polish"); 2];
    union.selectors[repair] = branch("repair");
    union.weights = vec![1, 1];
    let context = with_repairs(vec![
        ConflictRepair::new("repair", fix::<false>),
        ConflictRepair::new("polish", fix::<true>),
    ]);
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let desc = descriptor();
    let initial = Shifts {
        workers: [vec![Some(0); BROKEN], vec![Some(1); STEPS], vec![Some(2)]].concat(),
        score: None,
        candidates: vec![0, 1, 2, 3],
    };
    let scores = rules(&initial);
    let director = ScoreDirector::with_replicas(initial, scores, rules, &desc, |s, i| {
        usize::from(i == 0) * s.workers.len()
    });
    let mut scope = SolverScope::new(director).with_seed(7);
    enable_recovery_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    let repaired = &scope.best_solution().unwrap().workers[..BROKEN];
    assert_eq!(repaired, [Some(2); BROKEN]);
    let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    trace.choices.remove(0)
}

#[test]
fn feasible_search_starts_from_base_shares_after_a_one_sided_repair() {
    for repair in 0..2 {
        let polish = 1 - repair;
        let report = run(repair, MoveThreadCount::None);
        let lanes: Vec<_> = turns(&report)
            .into_iter()
            .map(|(_, lane, attempts, yielded, trial)| {
                assert_eq!((attempts, yielded), (1, true));
                assert!(matches!(trial, Trial::Retain(_)));
                lane
            })
            .collect();
        assert_eq!(lanes.len(), STEPS);
        let last = lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| **lane == repair)
            .nth(BROKEN - 1)
            .unwrap()
            .0;
        let (repairing, feasible) = lanes.split_at(last + 1);
        // Leave the repair context part way through its third window.
        assert!((33..48).contains(&repairing.len()), "{}", repairing.len());
        let count = |window: &[usize], lane| window.iter().filter(|&&l| l == lane).count();
        assert_eq!(count(&repairing[16..32], repair), 12);

        // Inherited shares or debt would repeat the repair lane, and an
        // inherited partial window would settle before the sixteenth turn.
        assert!(feasible[..16].windows(2).all(|pair| pair[0] != pair[1]));
        assert_eq!(count(&feasible[16..32], polish), 12);
        let shares: Vec<_> = report
            .updates
            .iter()
            .map(|(node, weights)| {
                assert_eq!(*node, 2);
                [weights[repair], weights[polish]]
            })
            .collect();
        assert_eq!(shares.len(), 2 + feasible.len() / 16);
        assert_eq!(shares[0], [3, 1]);
        assert!(shares[1][0] > shares[1][1]);
        assert_eq!(shares[2], [1, 3]);

        assert_eq!(report.context_changes, 2);
        let root = &report.nodes[2];
        assert_eq!(root[repair].direct_gain, 4 * BROKEN as u128);
        assert_eq!(
            root[polish].direct_gain,
            4 * count(feasible, polish) as u128
        );
        assert_eq!(
            root.iter().map(|lane| lane.repair_commits).sum::<u64>(),
            repairing.len() as u64
        );

        let parallel = run(repair, MoveThreadCount::Count(2.try_into().unwrap()));
        assert_eq!(parallel.updates, report.updates);
        assert_eq!(parallel.consumed, report.consumed);
    }
}
