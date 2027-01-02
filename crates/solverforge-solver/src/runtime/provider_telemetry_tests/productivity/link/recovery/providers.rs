use super::*;

const ESCAPE: usize = 3 * 16;
const STEPS: usize = ESCAPE + 1 + 3 * 16;

// Both providers can advance every row. Worker one is neutral, two improves
// coverage. The first ten alternating turns give left five gains, the first
// six give right three. Only right can improve after the escape row.
fn advance<const RIGHT: bool>(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    let Some(row) = plan.workers.iter().position(|&w| w == Some(0)) else {
        return vec![];
    };
    let gain = row < (if RIGHT { 6 } else { 10 }) || row == ESCAPE || (RIGHT && row > ESCAPE);
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    vec![RepairCandidate::new(
        "advance",
        vec![worker.set(row, Some(if gain { 2 } else { 1 }))],
    )]
}

// A constant hard penalty keeps the control in one repair history without
// changing any score comparison, proposal, or soft gain.
fn coverage<const REPAIR: bool>(_: &Shifts) -> impl ConstraintSet<Shifts, HardSoftScore> {
    let coverage = ConstraintFactory::<Shifts, HardSoftScore>::new()
        .for_each(source(
            (|s: &Shifts| s.workers.as_slice()) as fn(&Shifts) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ))
        .penalize(|worker: &Option<usize>| {
            HardSoftScore::of(i64::from(REPAIR), i64::from(*worker != Some(2)))
        })
        .named("Coverage");
    (coverage,)
}

fn decisions<const REPAIR: bool>() -> Vec<usize> {
    let mut cfg = change_pair(STEPS as u64);
    cfg.move_thread_count = MoveThreadCount::None;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.acceptor = Some(AcceptorConfig::LateAcceptance(Default::default()));
    let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut phase.move_selector else {
        unreachable!()
    };
    union.selectors = vec![branch("left"), branch("right")];
    union.weights = vec![1, 1];
    let context = with_repairs(vec![
        ConflictRepair::new("left", advance::<false>),
        ConflictRepair::new("right", advance::<true>),
    ]);
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let desc = descriptor();
    let initial = Shifts {
        workers: vec![Some(0); STEPS],
        score: None,
        candidates: vec![0, 1, 2],
    };
    let scores = coverage::<REPAIR>(&initial);
    let director =
        ScoreDirector::with_replicas(initial, scores, coverage::<REPAIR>, &desc, |s, i| {
            usize::from(i == 0) * s.workers.len()
        });
    let mut scope = SolverScope::new(director).with_seed(7);
    enable_recovery_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    let report = &trace.choices[0];
    let lanes: Vec<_> = turns(report)
        .into_iter()
        .map(|(_, lane, attempts, yielded, trial)| {
            assert_eq!((attempts, yielded), (1, true));
            assert!(matches!(trial, Trial::Retain(_)));
            lane
        })
        .collect();
    assert_eq!(lanes.len(), STEPS);
    assert_eq!(report.commits, STEPS as u64);
    let root = &report.nodes[2];
    assert_eq!(report.context_changes, if REPAIR { 1 } else { 2 });
    let plateau = root.iter().map(|lane| lane.plateau_commits).sum::<u64>();
    assert_eq!(plateau, u64::from(!REPAIR));
    let workers = &scope.working_solution().workers;
    assert_eq!(workers[..16].iter().filter(|&&w| w == Some(2)).count(), 8);
    assert_eq!(workers[16..ESCAPE], [Some(1); 32]);
    assert_eq!(workers[ESCAPE], Some(2));
    for (&worker, &lane) in workers[ESCAPE + 1..].iter().zip(&lanes[ESCAPE + 1..]) {
        assert_eq!(worker, Some(1 + lane));
    }
    let gains = workers.iter().filter(|&&w| w == Some(2)).count();
    assert_eq!(
        root.iter().map(|l| l.incumbent_gains).sum::<u64>(),
        gains as u64
    );
    assert_eq!(
        scope.best_score(),
        Some(&HardSoftScore::of(
            -(STEPS as i64) * i64::from(REPAIR),
            gains as i64 - STEPS as i64,
        ))
    );
    if !REPAIR {
        assert_eq!(root[lanes[ESCAPE]].plateau_commits, 1);
        assert_eq!(report.updates[0], (2, vec![9, 7]));
        assert_eq!(report.updates[1], (2, vec![70779, 59837]));
        assert_eq!(report.updates[2], (2, vec![69979, 60590]));
        assert!(report.shares[2][1].unwrap().0 > report.shares[2][0].unwrap().0);
    }
    lanes
}

#[test]
fn compiled_providers_resume_owed_turn_and_recover_after_two_dry_windows() {
    let live = decisions::<false>();
    let continuous = decisions::<true>();
    assert_eq!(live[..ESCAPE], continuous[..ESCAPE]);
    // Left got nine turns in each dry window. In the second it earned
    // only 16 * 70779 / 130616 turns, leaving right 0.33 turns in credit.
    // A restart from zero with the new 69979:60590 weights picks left.
    let resumed = &live[ESCAPE + 1..];
    assert_eq!(&resumed[..16], &continuous[ESCAPE..ESCAPE + 16]);
    assert_eq!(&resumed[..2], &[1, 0]);
    assert_ne!(resumed[0], continuous[ESCAPE + 1]);
    let right = |window: &[usize]| window.iter().filter(|&&lane| lane == 1).count();
    assert_eq!(right(&live[16..32]), 7);
    assert_eq!(right(&live[32..ESCAPE]), 7);
    assert!(right(&resumed[32..]) > 8);
    assert!(resumed.windows(9).all(|w| w.contains(&0) && w.contains(&1)));
}
