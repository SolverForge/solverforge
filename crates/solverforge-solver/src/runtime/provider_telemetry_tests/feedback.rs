#[path = "feedback/lifecycle.rs"]
mod lifecycle;

use super::*;
use solverforge_config::{MoveThreadCount, UnionMoveSelectorConfig, UnionSelectionOrder};
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn same_label_different_children_and_accepted_loser_gets_no_commit() {
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let union = |selectors| {
            MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
                selection_order: Some(UnionSelectionOrder::Sequential),
                selectors,
                ..Default::default()
            })
        };
        let mut cfg = config();
        cfg.move_thread_count = threads;
        let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
            unreachable!()
        };
        phase.move_selector = Some(union(vec![
            branch("empty"),
            union(vec![branch("left"), branch("right")]),
        ]));
        let mut runner = CompiledRuntimeRunner::compile(
            &mut cfg,
            with_repairs(vec![
                ConflictRepair::new("empty", |_, _| Vec::new()),
                ConflictRepair::new("left", |_, _| repairs_for(0)),
                ConflictRepair::new("right", |_, _| repairs_for(1)),
            ]),
        )
        .unwrap();
        let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0), Some(0), Some(1)]));
        enable_work_trace(&mut scope);
        scope.start_solving();
        runner.solve(&mut scope);
        let stats = scope.stats().snapshot();
        assert_eq!(stats.moves_accepted, 2);
        let trace = stats.candidate_trace.unwrap();
        let report = &trace.choices[0];
        let root = report.nodes.last().unwrap();
        assert_eq!(
            (root[0].attempts, root[0].failed, root[0].evaluated),
            (1, 1, 0)
        );
        assert_eq!((root[1].evaluated, root[1].committed), (2, 1));
        let nested = &report.nodes[3];
        let winner = usize::from(scope.working_solution().workers[1] == Some(2));
        assert_eq!((nested[0].accepted, nested[1].accepted), (1, 1));
        assert_eq!(nested[winner].committed, 1);
        assert_eq!(nested[winner].restorations, 1);
        assert_eq!(nested[winner].direct_gain, 4);
        assert_accepted_loser(&nested[1 - winner]);
        assert_eq!(root[1].direct_gain, 4);
        assert_eq!(root[1].work.scores, 2);
        assert_eq!(root[1].work.undos, 2);
        assert_eq!(root[1].work.endpoints, 2);
        assert_eq!(report.commits, stats.moves_applied);
        assert_eq!(report.commits, 1);
    }
}

fn assert_accepted_loser(loser: &crate::stats::choice::Counts) {
    assert_eq!((loser.evaluated, loser.accepted), (1, 1));
    assert_eq!(
        (loser.committed, loser.direct_gain, loser.restorations),
        (0, 0, 0)
    );
    assert_eq!(loser.work.opens, 1);
    assert_eq!(loser.work.probes, 1);
    assert_eq!(loser.work.scores, 1);
    assert_eq!(loser.work.endpoints, 1);
    assert_eq!(loser.work.undos, 1);
    assert_eq!(loser.speculative_work, Default::default());
}

fn two_repairs(threads: MoveThreadCount) -> SolverConfig {
    let mut cfg = config();
    cfg.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
        UnionMoveSelectorConfig {
            selection_order: Some(UnionSelectionOrder::Sequential),
            selectors: vec![branch("left"), branch("right")],
            ..Default::default()
        },
    ));
    cfg
}

fn run_pair(
    mut cfg: SolverConfig,
    observe: Option<fn(&Shifts)>,
    stop: Option<&AtomicBool>,
    budget: Option<u64>,
) -> crate::stats::choice::WorkReport {
    let seed = cfg.random_seed;
    let mut runner = CompiledRuntimeRunner::compile(
        &mut cfg,
        seeded_repairs(
            seed,
            vec![
                ConflictRepair::new("left", |_, _| repairs_for(0)),
                ConflictRepair::new("right", |_, _| repairs_for(1)),
                ConflictRepair::new("disabled", |_, _| panic!("disabled provider reached")),
            ],
        ),
    )
    .unwrap();
    let mut director = ShiftDirector::new(vec![Some(0), Some(0), Some(1)]);
    director.observe_score = observe;
    let mut scope = SolverScope::new(director)
        .with_seed(seed.unwrap())
        .with_terminate(stop);
    scope.inphase_move_count_limit = budget;
    enable_work_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    let report = trace.choices.into_iter().next().unwrap();
    assert_eq!(report.nodes[2].len(), 2);
    for (row, lane) in report.nodes[2].iter().enumerate() {
        let applied = scope.working_solution().workers[row] == Some(2);
        assert_eq!(lane.committed, u64::from(applied));
    }
    report
}

#[test]
fn reversed_trial_completion_preserves_the_consumed_transcript() {
    use std::time::{Duration, Instant};
    static RIGHT: AtomicBool = AtomicBool::new(false);
    static LEFT: AtomicBool = AtomicBool::new(false);
    let mut winners = [false; 2];
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    for seed in 0..16 {
        RIGHT.store(false, Ordering::Release);
        LEFT.store(false, Ordering::Release);
        let mut cfg = two_repairs(MoveThreadCount::None);
        cfg.random_seed = Some(seed);
        let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
            unreachable!()
        };
        let pair = phase.move_selector.take().unwrap();
        phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
            UnionMoveSelectorConfig {
                weighting: Some(solverforge_config::UnionWeighting::Fixed),
                weights: vec![1, 0],
                selectors: vec![pair, branch("disabled")],
                ..Default::default()
            },
        ));
        let expected = run_pair(cfg.clone(), None, None, None);
        cfg.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
        let actual = pool.install(|| {
            run_pair(
                cfg,
                Some(|plan| {
                    if plan.workers[1] == Some(2) && !RIGHT.load(Ordering::Acquire) {
                        crate::phase::localsearch::AFTER_OUTPUT.with(|hook| {
                            hook.set(Some(|index| {
                                assert_eq!(index, 1);
                                RIGHT.store(true, Ordering::Release);
                            }));
                        });
                    }
                    if plan.workers[0] == Some(2) {
                        let start = Instant::now();
                        while !RIGHT.load(Ordering::Acquire) {
                            assert!(
                                start.elapsed() < Duration::from_secs(5),
                                "second evaluator did not publish the right trial"
                            );
                            std::hint::spin_loop();
                        }
                        LEFT.store(true, Ordering::Release);
                    }
                }),
                None,
                None,
            )
        });
        assert!(LEFT.load(Ordering::Acquire));
        assert_eq!(expected, actual, "seed {seed}");
        assert_eq!(actual.nodes.last().unwrap()[1], Default::default());
        let pair = &actual.nodes[2];
        let winner = pair.iter().position(|c| c.committed == 1).unwrap();
        assert_eq!(pair[winner].direct_gain, 4);
        assert_accepted_loser(&pair[1 - winner]);
        winners[winner] = true;
    }
    assert_eq!(winners, [true, true]);
}

#[test]
fn cancellation_discards_retained_gain_but_a_move_limit_commits() {
    static STOP: AtomicBool = AtomicBool::new(false);
    let cancelled = run_pair(
        two_repairs(MoveThreadCount::None),
        Some(|plan| {
            if plan.workers[0] == Some(2) {
                STOP.store(true, Ordering::Release);
            }
        }),
        Some(&STOP),
        None,
    );
    let root = cancelled.nodes.last().unwrap();
    assert_eq!(root[0].accepted, 1);
    assert_eq!((cancelled.commits, root[0].direct_gain), (0, 0));
    let limited = run_pair(two_repairs(MoveThreadCount::None), None, None, Some(1));
    let root = limited.nodes.last().unwrap();
    assert_eq!(
        (limited.commits, root[0].direct_gain, root[1].evaluated),
        (1, 4, 0)
    );
}
#[test]
fn adaptive_first_accepted_never_opens_a_speculative_provider() {
    use std::sync::atomic::AtomicUsize;
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn guarded(plan: &Shifts, limits: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
        assert_eq!(
            CALLS.fetch_add(1, Ordering::SeqCst),
            0,
            "pulled past first accepted repair"
        );
        repairs(plan, limits)
    }
    let run = |threads, seed, fixed| {
        CALLS.store(0, Ordering::SeqCst);
        let mut cfg = two_repairs(threads);
        cfg.random_seed = Some(seed);
        cfg.search_policy = Some(solverforge_config::SearchPolicy::Adaptive);
        let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
            unreachable!()
        };
        phase.forager = Some(ForagerConfig::FirstAccepted {});
        let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut phase.move_selector else {
            unreachable!()
        };
        union.selection_order = Some(UnionSelectionOrder::StratifiedRandom);
        let expected = if fixed {
            union.weighting = Some(solverforge_config::UnionWeighting::Fixed);
            union.weights = vec![3, 1];
            [Some((3, 4)), Some((1, 4))]
        } else {
            [Some((1, 2)); 2]
        };
        let mut runner = CompiledRuntimeRunner::compile(
            &mut cfg,
            seeded_repairs(
                Some(seed),
                vec![
                    ConflictRepair::new("left", guarded),
                    ConflictRepair::new("right", guarded),
                ],
            ),
        )
        .unwrap();
        let mut scope =
            SolverScope::new(ShiftDirector::new(vec![Some(0), Some(0), Some(1)])).with_seed(seed);
        enable_work_trace(&mut scope);
        scope.start_solving();
        runner.solve(&mut scope);
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(scope.working_solution().workers[0], Some(2));
        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        assert_eq!(trace.choices[0].commits, 1);
        assert!(trace.choices[0].updates.is_empty());
        assert_eq!(trace.choices[0].shares[2], expected);
        // Six raw rows enter normalization, including duplicates and invalid
        // edits. Only the first winner is scored; its sibling stays unopened.
        for lane in &trace.choices[0].nodes[2] {
            let reached = u128::from(lane.committed);
            assert_eq!(lane.work.opens, reached);
            assert_eq!(lane.work.probes, 6 * reached);
            assert_eq!(lane.work.scores, reached);
            assert_eq!(lane.speculative_work, Default::default());
        }
        trace.choices
    };
    for seed in 0..16 {
        for fixed in [false, true] {
            assert_eq!(
                run(MoveThreadCount::None, seed, fixed),
                run(MoveThreadCount::Count(2.try_into().unwrap()), seed, fixed)
            );
        }
    }
}

#[test]
fn cancelled_repair_does_not_invoke_the_next_provider() {
    use std::sync::atomic::AtomicUsize;

    static STOP: AtomicBool = AtomicBool::new(false);
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static CANCEL: AtomicBool = AtomicBool::new(false);
    fn provider(plan: &Shifts, limits: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
        CALLS.fetch_add(1, Ordering::SeqCst);
        STOP.store(CANCEL.load(Ordering::SeqCst), Ordering::SeqCst);
        repairs(plan, limits)
    }
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        for cancel in [false, true] {
            STOP.store(false, Ordering::SeqCst);
            CALLS.store(0, Ordering::SeqCst);
            CANCEL.store(cancel, Ordering::SeqCst);
            let mut cfg = config();
            cfg.move_thread_count = threads.clone();
            let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
                unreachable!()
            };
            let Some(MoveSelectorConfig::ConflictRepairMoveSelector(selector)) =
                &mut phase.move_selector
            else {
                unreachable!()
            };
            selector.constraints = vec!["left".into(), "right".into()];
            let context = with_repairs(vec![
                ConflictRepair::new("left", provider),
                ConflictRepair::new("right", provider),
            ]);
            let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
            let initial = [Some(0), Some(0), Some(1)];
            let mut scope =
                SolverScope::new(ShiftDirector::new(initial.to_vec())).with_terminate(Some(&STOP));
            scope.start_solving();
            runner.solve(&mut scope);
            if cancel {
                assert_eq!(CALLS.load(Ordering::SeqCst), 1);
                assert_eq!(scope.stats().conflict_repair_exposed(), 0);
                assert_eq!(scope.working_solution().workers, initial);
                assert_eq!(scope.stats().step_count(), 0);
            } else {
                assert_eq!(CALLS.load(Ordering::SeqCst), 2);
                assert_eq!(scope.stats().step_count(), 1);
            }
        }
    }
}

#[test]
fn disabled_path_has_no_learning_storage() {
    use crate::stats::choice::Ledger;
    use solverforge_config::SearchPolicy;

    for adaptive in [false, true] {
        let run = |trace| {
            let mut cfg = two_repairs(MoveThreadCount::None);
            cfg.search_policy = Some(if adaptive {
                SearchPolicy::Adaptive
            } else {
                SearchPolicy::Static
            });
            let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
                unreachable!()
            };
            let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut phase.move_selector
            else {
                unreachable!()
            };
            union.selection_order = Some(UnionSelectionOrder::StratifiedRandom);
            Ledger::take_feedback_storage();
            let seed = cfg.random_seed;
            let mut runner = CompiledRuntimeRunner::compile(
                &mut cfg,
                seeded_repairs(
                    seed,
                    vec![
                        ConflictRepair::new("left", |_, _| repairs_for(0)),
                        ConflictRepair::new("right", |_, _| repairs_for(1)),
                    ],
                ),
            )
            .unwrap();
            let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0), Some(0), Some(1)]))
                .with_seed(seed.unwrap());
            if trace {
                enable_work_trace(&mut scope);
            }
            scope.start_solving();
            runner.solve(&mut scope);
            let (layouts, histories, policies, slots) = Ledger::take_feedback_storage();
            assert_eq!(layouts, usize::from(adaptive || trace));
            assert_eq!(slots != 0, adaptive);
            assert_eq!(histories, usize::from(adaptive || trace));
            assert_eq!(policies, usize::from(adaptive));
            let stats = scope.stats().snapshot();
            assert_eq!((stats.moves_evaluated, stats.moves_applied), (2, 1));
            assert_eq!(stats.candidate_trace.is_some(), trace);
            if let Some(trace) = stats.candidate_trace {
                assert_eq!(trace.choices[0].commits, 1);
            }
            let workers: [Option<usize>; 3] = scope
                .working_solution()
                .workers
                .as_slice()
                .try_into()
                .unwrap();
            workers
        };
        assert_eq!(run(false), run(true));
    }
}
