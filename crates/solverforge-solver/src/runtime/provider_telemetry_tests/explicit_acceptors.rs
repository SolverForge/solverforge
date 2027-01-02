//! The selector may learn without changing an explicitly configured acceptor.
use super::*;
use crate::stats::choice::WorkReport;
use crate::stats::{CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan};
use solverforge_config::{
    DiversifiedLateAcceptanceConfig, LateAcceptanceConfig, MoveThreadCount, SearchPolicy,
    SimulatedAnnealingCalibrationConfig, SimulatedAnnealingConfig, UnionMoveSelectorConfig,
    UnionSelectionOrder,
};
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

// Both lanes advance the same shift, so learning cannot change the score sequence.
const PEAK: usize = 41;
const DIP: usize = PEAK + 1;

fn advance(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    let next = plan.workers[0].unwrap() + 1;
    vec![RepairCandidate::new(
        "advance",
        vec![worker.set(0, Some(next))],
    )]
}

fn losses(_: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    vec![
        RepairCandidate::new("one", vec![worker.set(0, Some(DIP))]),
        RepairCandidate::new("three", vec![worker.set(0, Some(0))]),
    ]
}

fn solve(acceptor: AcceptorConfig, policy: SearchPolicy) -> (usize, WorkReport) {
    let hard = matches!(acceptor, AcceptorConfig::DiversifiedLateAcceptance(_));
    let annealing = matches!(acceptor, AcceptorConfig::SimulatedAnnealing(_));
    let start = if annealing {
        PEAK
    } else if hard {
        PEAK - 1
    } else {
        0
    };
    let providers = if annealing {
        // Keep the two calibration samples in source order.
        vec![
            ConflictRepair::new("left", losses),
            ConflictRepair::new("right", |_, _| vec![]),
        ]
    } else {
        vec![
            ConflictRepair::new("left", advance),
            ConflictRepair::new("right", advance),
        ]
    };
    let mut cfg = config();
    cfg.search_policy = Some(policy);
    cfg.move_thread_count = MoveThreadCount::None;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.acceptor = Some(acceptor);
    phase.forager = Some(ForagerConfig::FirstAccepted {});
    phase.termination.as_mut().unwrap().step_count_limit = Some((DIP - start) as u64);
    phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
        UnionMoveSelectorConfig {
            selection_order: Some(UnionSelectionOrder::StratifiedRandom),
            selectors: vec![branch("left"), branch("right")],
            ..Default::default()
        },
    ));
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, with_repairs(providers)).unwrap();
    let plan = Shifts {
        score: None,
        workers: vec![Some(start)],
        candidates: (0..=DIP).collect(),
    };
    let cost = IncrementalUniConstraint::new(
        ConstraintRef::new("", "cost"),
        ImpactType::Penalty,
        source(
            (|p: &Shifts| p.workers.as_slice()) as fn(&Shifts) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Shifts, _: &Option<usize>| true,
        move |worker: &Option<usize>| {
            let loss = match *worker {
                Some(PEAK) => 0,
                Some(DIP) => 1,
                _ => 3,
            };
            if hard {
                HardSoftScore::of(loss, 0)
            } else {
                HardSoftScore::of(0, loss)
            }
        },
        hard,
    );
    let director = ScoreDirector::with_descriptor(plan, (cost,), descriptor(), |p, index| {
        usize::from(index == 0) * p.workers.len()
    });
    let mut scope = SolverScope::new(director).with_seed(7);
    let empty = std::iter::empty::<(String, String)>;
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "explicit".into(),
            CandidateTraceExecutionPolicy::known("test", empty()),
            CandidateTracePhasePlan::known("test", empty(), vec![]),
            None,
        ),
        64,
    );
    scope.start_solving();
    runner.solve(&mut scope);
    let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
    (
        scope.working_solution().workers[0].unwrap(),
        trace.choices.remove(0),
    )
}

#[test]
fn explicit_late_acceptance_keeps_its_lag_under_adaptive_selection() {
    for policy in [SearchPolicy::Static, SearchPolicy::Adaptive] {
        // Neutral windows would shorten the lag to one. The configured lag of
        // two still compares the dip (-1) with the plateau (-3), not the peak.
        let (worker, report) = solve(
            AcceptorConfig::LateAcceptance(LateAcceptanceConfig {
                late_acceptance_size: Some(2),
            }),
            policy,
        );
        assert_eq!(report.updates.is_empty(), policy == SearchPolicy::Static);
        assert_eq!((worker, report.commits), (DIP, DIP as u64));
    }
}

#[test]
fn explicit_diversified_acceptance_keeps_its_threshold_under_adaptive_selection() {
    for policy in [SearchPolicy::Static, SearchPolicy::Adaptive] {
        // Adaptive reanchoring would erase the old hard threshold on reaching
        // feasibility. Explicit diversified acceptance still admits -1 over -3.
        let (worker, report) = solve(
            AcceptorConfig::DiversifiedLateAcceptance(DiversifiedLateAcceptanceConfig {
                late_acceptance_size: Some(2),
            }),
            policy,
        );
        assert_eq!((worker, report.commits), (DIP, 2));
    }
}

#[test]
fn explicit_annealing_keeps_mean_calibration_under_adaptive_selection() {
    for policy in [SearchPolicy::Static, SearchPolicy::Adaptive] {
        // The configured mean of losses 1 and 3 clears the temperature cutoff;
        // adaptive calibration's lower median (1) would reject the second loss.
        let (worker, report) = solve(
            AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
                hill_climbing_temperature: Some(1.5e9),
                calibration: Some(SimulatedAnnealingCalibrationConfig {
                    sample_size: Some(2),
                    target_acceptance_probability: Some(0.999_999_999),
                    fallback_temperature: Some(0.0),
                }),
                ..Default::default()
            }),
            policy,
        );
        assert_eq!((worker, report.commits), (0, 1));
    }
}
