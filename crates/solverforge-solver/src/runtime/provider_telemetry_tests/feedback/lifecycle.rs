use super::*;
use crate::manager::SolverRuntime;
use crate::phase::partitioned::{
    config::PartitionedSearchConfig,
    execution::solve_partitioned,
    partitioner::{FunctionalPartitioner, ThreadCount},
};
use crate::realtime::problem_change::ClosureProblemChange;
use crate::stats::{
    choice::WorkReport, CandidateTraceExecutionPolicy, CandidateTraceHeader,
    CandidateTracePhasePlan,
};
use rand::{rngs::StdRng, RngExt, SeedableRng};
use solverforge_core::score::SoftScore;
use solverforge_core::{ConstraintRef, ConstraintWeights, ImpactType};
use solverforge_scoring::{
    constraint::incremental::IncrementalUniConstraint,
    stream::collection_extract::{source, ChangeSource},
    ScoreDirector, WeightedMode,
};
use std::{cell::Cell, num::NonZeroUsize};

#[derive(Debug, Clone)]
struct Plan {
    rows: Vec<Option<usize>>,
    weights: ConstraintWeights,
    score: Option<SoftScore>,
}
impl PlanningSolution for Plan {
    type Score = SoftScore;
    const HAS_CONSTRAINT_WEIGHTS: bool = true;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
    fn constraint_weights(&self) -> Option<&ConstraintWeights> {
        Some(&self.weights)
    }
}

fn weights(changed: bool) -> ConstraintWeights {
    let mut weights = ConstraintWeights::new();
    weights.set("cost", if changed { 10 } else { 2 });
    weights.set("extra", if changed { 30 } else { 0 });
    weights
}
fn plan(value: usize, changed: bool) -> Plan {
    Plan {
        rows: vec![Some(value)],
        weights: weights(changed),
        score: None,
    }
}
fn descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Shift", TypeId::of::<Option<usize>>(), "rows")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Shift",
                "rows",
                |p: &Plan| &p.rows,
                |p: &mut Plan| &mut p.rows,
            )))
            .with_variable(
                VariableDescriptor::genuine("worker")
                    .with_logical_id(VariableId(0))
                    .with_value_range_type(ValueRangeType::EntityDependent)
                    .with_usize_accessors(
                        |row| *row.downcast_ref::<Option<usize>>().unwrap(),
                        |row, v| *row.downcast_mut::<Option<usize>>().unwrap() = v,
                    ),
            ),
    )
}
fn director(plan: Plan) -> impl Director<Plan> {
    let rows = || {
        source(
            (|p: &Plan| p.rows.as_slice()) as fn(&Plan) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        )
    };
    let cost = IncrementalUniConstraint::new(
        ConstraintRef::new("", "cost"),
        ImpactType::Penalty,
        rows(),
        |_: &Plan, _: &Option<usize>| true,
        |row: &Option<usize>| SoftScore::of(3 - row.unwrap() as i64),
        false,
    );
    let extra = IncrementalUniConstraint::new(
        ConstraintRef::new("", "extra"),
        ImpactType::Penalty,
        rows(),
        |_: &Plan, row: &Option<usize>| *row == Some(2),
        |_: &Option<usize>| SoftScore::of(1),
        false,
    );
    ScoreDirector::<Plan, _, _, WeightedMode>::with_descriptor_in_mode(
        plan,
        (cost, extra),
        descriptor(),
        |p, _| p.rows.len(),
    )
}

// Interrupt after a learned window and a partial one, with live scheduling debt
// and maxima. Only the weights change: the old best (2) becomes the worst.
const PREFIX: u64 = 23;
thread_local! {
    static CHANGE: Cell<Option<(SolverRuntime<Plan>,u64)>> = const { Cell::new(None) };
}
fn cycle(plan: &Plan, _: RepairLimits) -> Vec<RepairCandidate<Plan>> {
    if let Some((job, left)) = CHANGE.take() {
        if left == 0 {
            job.submit_problem_change_for_test(Box::new(ClosureProblemChange::<Plan, _>::new(
                "reweight",
                |d| {
                    assert_eq!(d.working_solution().rows, [Some(2)]);
                    d.working_solution_mut().weights = weights(true);
                },
            )))
            .unwrap();
        } else {
            CHANGE.set(Some((job, left - 1)));
        }
    }
    let target = ScalarTarget::from_descriptor_index(0, "worker");
    let next = [2, 0, 1][plan.rows[0].unwrap()];
    vec![RepairCandidate::new(
        "cycle",
        vec![target.set(0, Some(next))],
    )]
}

fn runner(steps: u64) -> CompiledRuntimeRunner<Plan, usize, Meter, Meter> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Shift",
        |p: &Plan| p.rows.len(),
        "worker",
        |p: &Plan, i, _| p.rows[i],
        |p: &mut Plan, i, _, v| p.rows[i] = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2],
        },
        false,
    );
    let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_conflict_repairs(vec![
        ConflictRepair::new("left", cycle),
        ConflictRepair::new("right", cycle),
    ]);
    let mut cfg = two_repairs(MoveThreadCount::None);
    cfg.search_policy = Some(solverforge_config::SearchPolicy::Adaptive);
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.termination.as_mut().unwrap().step_count_limit = Some(steps);
    phase.forager = Some(ForagerConfig::FirstAccepted {});
    phase.acceptor = Some(AcceptorConfig::LateAcceptance(Default::default()));
    let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut phase.move_selector else {
        unreachable!()
    };
    union.selection_order = Some(UnionSelectionOrder::StratifiedRandom);
    let seed = cfg.random_seed;
    CompiledRuntimeRunner::compile(
        &mut cfg,
        SearchContext::new(descriptor(), model, seed).unwrap(),
    )
    .unwrap()
}

fn observed<D: Director<Plan>>(scope: &mut SolverScope<'_, Plan, D>, steps: u64) -> WorkReport {
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "lifecycle".into(),
            CandidateTraceExecutionPolicy::known("test", std::iter::empty::<(String, String)>()),
            CandidateTracePhasePlan::known(
                "test",
                std::iter::empty::<(String, String)>(),
                Vec::new(),
            ),
            None,
        ),
        64,
    );
    runner(steps).solve(scope);
    let mut reports = scope.stats().snapshot().candidate_trace.unwrap().choices;
    assert_eq!(reports.len(), 1);
    let report = reports.pop().unwrap();
    assert_eq!(report.commits, steps);
    assert_eq!(
        report.consumed.iter().filter(|turn| turn.0 == 2).count(),
        steps as usize
    );
    let lanes = report.nodes.last().unwrap();
    // Both lanes reach the same best, but only the first promotes it. The
    // other can earn working credit only if its old maximum was forgotten.
    assert_eq!(lanes.iter().map(|l| l.incumbent_gains).sum::<u64>(), 1);
    assert!(lanes
        .iter()
        .any(|l| l.incumbent_gains == 0 && l.direct_gain > 0));
    let (_, shares) = report.updates.iter().find(|(node, _)| *node == 2).unwrap();
    // Sixteen alternating turns cost the same on both lanes. Credits 4:1
    // yield Q16 rates 1.3:0.7. A stale maximum suppresses the second
    // credit and produces 3:1 shares instead.
    let first = lanes
        .iter()
        .position(|lane| lane.incumbent_gains == 1)
        .unwrap();
    assert_eq!([shares[first], shares[1 - first]], [85_197, 45_875]);
    let turns: Vec<_> = report
        .consumed
        .iter()
        .filter(|turn| turn.0 == 2)
        .map(|turn| turn.1)
        .collect();
    assert!(turns[..16]
        .iter()
        .copied()
        .eq([first, 1 - first].into_iter().cycle().take(16)));
    if steps == PREFIX {
        // Both lanes have a live maximum, and neither has consumed its
        // exact fractional entitlement when the phase stops.
        for (lane, weight) in shares.iter().enumerate() {
            let served = turns[16..].iter().filter(|&&i| i == lane).count() as u64;
            assert!(served > 0);
            assert_ne!(served * shares.iter().sum::<u64>(), (PREFIX - 16) * weight);
        }
    }
    report
}

#[test]
fn restart_discards_stale_credit_after_weight_replacement() {
    let seed = 7;
    let mut prefix = SolverScope::new(director(plan(0, false))).with_seed(seed);
    prefix.start_solving();
    observed(&mut prefix, PREFIX);
    assert_eq!(prefix.best_score(), Some(&SoftScore::of(-2)));

    let mut fresh = SolverScope::new(director(plan(2, true))).with_seed(seed);
    fresh.start_solving();
    // Each step, including the interrupted one, has drawn its step seed.
    for _ in 0..=PREFIX {
        let _ = fresh.rng().random::<u64>();
    }
    let expected = observed(&mut fresh, 32);
    let job = SolverRuntime::detached();
    let mut scope = SolverScope::new(director(plan(0, false)))
        .with_seed(seed)
        .with_runtime(Some(job));
    scope.start_solving();
    CHANGE.set(Some((job, PREFIX)));
    let actual = observed(&mut scope, 32);
    assert_eq!(scope.stats().problem_changes_applied(), 1);
    assert_eq!(scope.stats().moves_applied(), PREFIX + 32);
    assert_eq!(scope.best_score(), Some(&SoftScore::of(-20)));
    assert_eq!(actual, expected);
}

#[test]
fn partition_children_start_with_fresh_shares_debt_and_maxima() {
    let mut input = plan(0, false);
    input.rows.push(Some(0));
    let mut parent = SolverScope::new(director(input)).with_seed(7);
    parent.start_solving();
    let partitioner = FunctionalPartitioner::new(
        |p: &Plan| p.rows.iter().map(|row| plan(row.unwrap(), false)).collect(),
        |_: &Plan, parts: Vec<Plan>| Plan {
            rows: parts.into_iter().map(|p| p.rows[0]).collect(),
            ..plan(0, false)
        },
    );
    let mut seeds = StdRng::seed_from_u64(7);
    let expected = [(); 2].map(|_| {
        let mut fresh = SolverScope::new(director(plan(0, false))).with_seed(seeds.random());
        fresh.start_solving();
        observed(&mut fresh, PREFIX)
    });
    let index = std::sync::atomic::AtomicUsize::new(0);
    // Reuse one thread so even worker-local leakage affects the second child.
    solve_partitioned(
        &mut parent,
        &partitioner,
        &PartitionedSearchConfig {
            thread_count: ThreadCount::Specific(NonZeroUsize::MIN),
            log_progress: false,
        },
        None,
        |_, part| director(part),
        &|child| {
            let i = index.fetch_add(1, Ordering::Relaxed);
            assert_eq!(observed(child, PREFIX), expected[i]);
        },
    );
    assert_eq!(index.load(Ordering::Relaxed), 2);
    assert_eq!(parent.working_solution().rows, [Some(2), Some(2)]);
    assert_eq!(parent.best_score(), Some(&SoftScore::of(-4)));
}
