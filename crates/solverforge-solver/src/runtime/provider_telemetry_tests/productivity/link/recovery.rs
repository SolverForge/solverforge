use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::planning::ScalarGroup;
use crate::stats::choice::WorkReport;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::stream::ConstraintFactory;
use solverforge_scoring::{ConstraintSet, ScoreDirector};

// Each cohort has one legal worker. Releasing worker zero saves two hard
// points, filling a vacancy with worker one saves one. BestScore must switch
// families once the first cohort is empty, without a phase or context reset.
const N: usize = 12;
// AssignmentMoveFamily ordinals within the single grouped leaf.
const ASSIGN: usize = 15;
const RELEASE: usize = 16;

fn constraints(_: &Shifts) -> impl ConstraintSet<Shifts, HardSoftScore> {
    let coverage = ConstraintFactory::<Shifts, HardSoftScore>::new()
        .for_each(source(
            (|s: &Shifts| s.workers.as_slice()) as fn(&Shifts) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ))
        .penalize(|worker: &Option<usize>| {
            HardSoftScore::of(
                match worker {
                    Some(0) => 3,
                    None => 1,
                    Some(_) => 0,
                },
                0,
            )
        })
        .named("Coverage");
    (coverage,)
}

fn run(steps: usize, threads: MoveThreadCount) -> WorkReport {
    let mut cfg = config();
    cfg.search_policy = Some(SearchPolicy::Adaptive);
    cfg.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.move_selector = None;
    phase.termination.as_mut().unwrap().step_count_limit = Some(steps as u64);
    let mut slot = shift_slot();
    slot.value_source = ValueSource::EntitySlice {
        values_for_entity: |_, row, _| if row < N { &[0] } else { &[1] },
    };
    let groups = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "worker"),
        )
        .with_required_entity(|_: &Shifts, _| false)],
        &[slot],
    );
    let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);
    let context: SearchContext<Shifts, usize, Meter, Meter> =
        SearchContext::new(descriptor(), model, Some(7)).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let desc = descriptor();
    let initial = Shifts {
        workers: [vec![Some(0); N], vec![None; N]].concat(),
        score: None,
        candidates: vec![0, 1],
    };
    let scores = constraints(&initial);
    let director = ScoreDirector::with_replicas(initial, scores, constraints, &desc, |s, i| {
        usize::from(i == 0) * s.workers.len()
    });
    let mut scope = SolverScope::new(director).with_seed(7);
    enable_recovery_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    let report = trace.choices.remove(0);
    let workers = &scope.best_solution().unwrap().workers;
    assert_eq!(&workers[..N], &[None; N]);
    assert_eq!(
        workers[N..].iter().filter(|&&w| w == Some(1)).count(),
        steps - N
    );
    assert_eq!(
        workers.iter().filter(|w| w.is_none()).count(),
        3 * N - steps
    );
    assert_eq!(&scope.working_solution().workers, workers);
    assert_eq!(
        scope.best_score(),
        Some(&HardSoftScore::of(-((3 * N - steps) as i64), 0))
    );
    assert_eq!(report.commits, steps as u64);
    // The only context change is entry into infeasible repair.
    assert_eq!(report.context_changes, 1);
    report
}

fn enable_recovery_trace<D: Director<Shifts>>(scope: &mut SolverScope<'_, Shifts, D>) {
    use crate::stats::{
        CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan,
    };
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "compiled-choices".to_string(),
            CandidateTraceExecutionPolicy::known("test", std::iter::empty::<(String, String)>()),
            CandidateTracePhasePlan::known(
                "test",
                std::iter::empty::<(String, String)>(),
                Vec::new(),
            ),
            None,
        ),
        16384,
    );
}

#[path = "recovery/feasible.rs"]
mod feasible;
#[path = "recovery/providers.rs"]
mod providers;

#[test]
fn grouped_family_recovers_after_objective_shift() {
    use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
    let early = run(N, MoveThreadCount::None);
    let full = run(2 * N, MoveThreadCount::None);
    assert!(full.consumed.starts_with(&early.consumed));
    assert!(full.updates.starts_with(&early.updates));
    let node = full
        .nodes
        .iter()
        .position(|row| row.len() == 1 + FAMILY_COUNT)
        .unwrap();
    let before = &early.nodes[node][1..];
    let after = &full.nodes[node][1..];
    assert_eq!(before[RELEASE].committed, N as u64);
    assert_eq!(before[ASSIGN].committed, 0);
    assert_eq!(before[RELEASE].direct_gain, 4 * N as u128);
    assert!(before[ASSIGN].evaluated > 0);
    assert_eq!(after[RELEASE].committed, N as u64);
    assert_eq!(after[ASSIGN].committed, N as u64);
    assert_eq!(after[ASSIGN].direct_gain, 4 * N as u128);
    for (a, b) in before.iter().zip(after) {
        assert!(a.attempts > 0 && b.attempts > a.attempts);
    }
    let prior = &early.shares[node][1..];
    let recovered = &full.shares[node][1..];
    assert!(prior[RELEASE].unwrap().0 > prior[ASSIGN].unwrap().0);
    assert!(recovered[ASSIGN].unwrap().0 > recovered[RELEASE].unwrap().0);
    for (first, last) in prior.iter().zip(recovered) {
        assert!(first.unwrap().0 > 0 && last.unwrap().0 > 0);
    }
    // Check an actual decision after the reversal, not a share computed
    // only when the phase is already over. Compare the final step with
    // feedback disconnected at the same seed and score.
    let late = run(2 * N - 1, MoveThreadCount::None);
    assert!(full.consumed.starts_with(&late.consumed));
    let late_weights = &late.shares[node][1..];
    assert!(late_weights[ASSIGN].unwrap().0 > late_weights[RELEASE].unwrap().0);
    FREEZE_SHARES.set(true);
    let frozen_late = run(2 * N - 1, MoveThreadCount::None);
    let frozen = run(2 * N, MoveThreadCount::None);
    FREEZE_SHARES.set(false);
    assert_eq!(frozen.updates.first(), full.updates.first());
    assert!(frozen.consumed.starts_with(&frozen_late.consumed));
    let final_order = |report: &WorkReport, prefix: &WorkReport| {
        report.consumed[prefix.consumed.len()..]
            .iter()
            .filter(|&&(id, lane, _, yielded, _)| id == node && lane > 0 && yielded)
            .map(|&(_, lane, ..)| lane - 1)
            .collect::<Vec<_>>()
    };
    let live = final_order(&full, &late);
    let fixed = final_order(&frozen, &frozen_late);
    assert_ne!(live, fixed);
    assert!(
        live.iter().take(6).filter(|&&lane| lane == ASSIGN).count()
            > fixed.iter().take(6).filter(|&&lane| lane == ASSIGN).count(),
        "{live:?} {fixed:?}"
    );
    for threads in [2, 4] {
        let parallel = run(2 * N, MoveThreadCount::Count(threads.try_into().unwrap()));
        assert_eq!(parallel.updates, full.updates);
        assert_eq!(parallel.consumed, full.consumed);
    }
}
