use super::*;
use solverforge_config::{
    MoveThreadCount, SearchPolicy, UnionMoveSelectorConfig, UnionSelectionOrder,
};

fn union_config(order: UnionSelectionOrder) -> SolverConfig {
    let mut cfg = config();
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.termination.as_mut().unwrap().step_count_limit = Some(48);
    phase.forager = Some(ForagerConfig::FirstAccepted {});
    phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
        UnionMoveSelectorConfig {
            selection_order: Some(order),
            selectors: vec![
                MoveSelectorConfig::ChangeMoveSelector(Default::default()),
                branch("empty"),
            ],
            ..Default::default()
        },
    ));
    cfg
}

fn solve(cfg: SolverConfig) -> crate::stats::choice::WorkReport {
    run_observed(cfg).0
}

fn run_observed(mut cfg: SolverConfig) -> (crate::stats::choice::WorkReport, Vec<Option<usize>>) {
    let seed = cfg.random_seed;
    let mut runner = CompiledRuntimeRunner::compile(
        &mut cfg,
        seeded_repairs(seed, vec![ConflictRepair::new("empty", |_, _| vec![])]),
    )
    .unwrap();
    let mut scope =
        SolverScope::new(ShiftDirector::new(vec![Some(0); 64])).with_seed(seed.unwrap());
    enable_work_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    (
        scope
            .stats()
            .snapshot()
            .candidate_trace
            .unwrap()
            .choices
            .remove(0),
        scope.working_solution().workers.clone(),
    )
}

#[test]
fn toml_adaptation_changes_consumed_choices() {
    let cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    let frozen = solve(cfg.clone());
    let mut parsed = SolverConfig::from_toml_str(&format!(
        "search_policy = \"adaptive\"\n{}",
        cfg.canonical_toml()
    ))
    .unwrap();
    assert_eq!(parsed.search_policy, Some(SearchPolicy::Adaptive));
    let learned = solve(parsed.clone());
    assert_eq!(learned.commits, 48);
    // Each change row costs five probes (domain, three values, current).
    // Six steps cost 6 * (5 + 2 pulls + endpoint + score + undo) vs
    // 6 * (open + failed pull). Only change gains, so rates are 9/8 and 3/4.
    assert_eq!(learned.nodes[2][0].work.probes, 48 * 5);
    let empty = &learned.nodes[2][1];
    assert_eq!(empty.work.opens, u128::from(empty.attempts));
    assert_eq!(empty.work.probes, 0);
    assert_eq!(learned.updates[0], (2, vec![3, 2]));
    // Weight windows by 1, 2, ..., 256: change costs 60,54,54,54,60,54,54,56,58
    // vs 12,10,10,10,12,10,10,8,10. Discounted work ratio: 28976:4888.
    assert_eq!(learned.updates[8], (2, vec![72514, 50855]));
    assert_ne!(learned.consumed, frozen.consumed);
    parsed.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
    let parallel = solve(parsed);
    assert_eq!(parallel.updates, learned.updates);
    assert_eq!(parallel.consumed, learned.consumed);
}

#[test]
fn unsupported_combination_has_path_error() {
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    cfg.phases.push(
        union_config(UnionSelectionOrder::RoundRobin)
            .phases
            .remove(0),
    );
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[1] else {
        unreachable!()
    };
    phase.search_policy = Some(SearchPolicy::Adaptive);
    let compile = |cfg: &SolverConfig| {
        CompiledRuntimeRunner::compile(
            &mut cfg.clone(),
            with_repairs(vec![ConflictRepair::new("empty", |_, _| vec![])]),
        )
    };
    let Err(error) = compile(&cfg) else {
        panic!("accepted adaptive scheduling for explicit round robin")
    };
    let message = error.to_string();
    assert!(message.contains("phases[1].search_policy"), "{message}");
    assert!(message.contains("stratified_random"), "{message}");
    assert!(message.contains("use static"), "{message}");
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[1] else {
        unreachable!()
    };
    phase.search_policy = Some(SearchPolicy::Static);
    compile(&cfg).unwrap();
}

#[test]
fn explicit_round_robin_remains_exact() {
    let mut cfg = union_config(UnionSelectionOrder::RoundRobin);
    // Auto calibrates from elapsed time. Compare all counters, including
    // discarded speculative work, under the same dispatch policy.
    cfg.move_thread_count = MoveThreadCount::None;
    let baseline = solve(cfg.clone());
    cfg.search_policy = Some(SearchPolicy::Static);
    assert_eq!(baseline, solve(cfg.clone()));
    cfg.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
    let parallel = solve(cfg.clone());
    cfg.search_policy = None;
    assert_eq!(parallel, solve(cfg.clone()));
    assert_eq!(parallel.consumed, baseline.consumed);
    cfg.move_thread_count = MoveThreadCount::Auto;
    assert_eq!(solve(cfg).consumed, baseline.consumed);
}
#[test]
fn both_live_branches_receive_fractional_credit() {
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    cfg.search_policy = Some(SearchPolicy::Static);
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.search_policy = Some(SearchPolicy::Adaptive);
    let Some(MoveSelectorConfig::UnionMoveSelector(u)) = &mut phase.move_selector else {
        unreachable!()
    };
    u.selectors[1] = u.selectors[0].clone();
    let report = solve(SolverConfig::from_toml_str(&cfg.canonical_toml()).unwrap());
    // Both lanes load a row each step. Count five probes per row, one per
    // pull and three extra units per scored trial. With window weights 2^0
    // through 2^8, work is 23628:24548 and wins are 1107:1337. The Q16
    // rates 63054:67971 have a common factor of three.
    for lane in &report.nodes[2] {
        assert_eq!(lane.work.probes, 48 * 5);
    }
    assert_eq!(report.updates[8], (2, vec![21018, 22657]));
    cfg.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
    let parallel = solve(cfg);
    assert_eq!(parallel.updates, report.updates);
    assert_eq!(parallel.consumed, report.consumed);
}
#[test]
fn single_group_changes_family_share() {
    use crate::builder::context::scalar::group::bind_scalar_groups;
    use crate::planning::ScalarGroup;

    let mut serial = None;
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let mut cfg = SolverConfig::from_toml_str(
            r#"
random_seed = 7
search_policy = "adaptive"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 80
"#,
        )
        .unwrap();
        cfg.move_thread_count = threads;
        let slot = shift_slot().with_candidate_values(|plan, _, _| &plan.candidates);
        let groups = bind_scalar_groups(
            vec![ScalarGroup::assignment(
                "assignment",
                ScalarTarget::from_descriptor_index(0, "worker"),
            )
            .with_required_entity(|_: &Shifts, _| true)],
            &[slot],
        );
        let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);
        let context: SearchContext<Shifts, usize, Meter, Meter> =
            SearchContext::new(descriptor(), model, Some(7)).unwrap();
        let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
        let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 18])).with_seed(7);
        enable_work_trace(&mut scope);
        scope.start_solving();
        runner.solve(&mut scope);
        let report = scope
            .stats()
            .snapshot()
            .candidate_trace
            .unwrap()
            .choices
            .remove(0);
        assert!(report
            .updates
            .iter()
            .any(|(_, weights)| weights.windows(2).any(|p| p[0] != p[1])));
        if let Some((updates, consumed)) = serial.take() {
            assert_eq!(report.updates, updates);
            assert_eq!(report.consumed, consumed);
        }
        serial = Some((report.updates, report.consumed));
    }
}
#[path = "productivity/link.rs"]
mod link;
#[path = "productivity/trap.rs"]
mod trap;
fn policy_of(plan: &crate::stats::CandidateTracePhasePlan) -> Option<(&str, &str)> {
    let attr = |key: &str| {
        plan.attributes
            .iter()
            .find(|a| a.key == key)
            .map(|a| a.value.as_str())
    };
    attr("search_policy")
        .zip(attr("search_policy_reason"))
        .or_else(|| plan.children.iter().find_map(policy_of))
}

#[test]
fn policy_precedence_reaches_the_compiled_runner() {
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    cfg.search_policy = Some(SearchPolicy::Adaptive);
    cfg.move_thread_count = MoveThreadCount::None;
    cfg.phases.push(
        union_config(UnionSelectionOrder::RoundRobin)
            .phases
            .remove(0),
    );
    cfg.phases.push(cfg.phases[0].clone());
    let PhaseConfig::LocalSearch(last) = &mut cfg.phases[2] else {
        unreachable!()
    };
    last.search_policy = Some(SearchPolicy::Static);
    let mut runner = CompiledRuntimeRunner::compile(
        &mut cfg,
        with_repairs(vec![ConflictRepair::new("empty", |_, _| vec![])]),
    )
    .unwrap();
    let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 64])).with_seed(7);
    enable_work_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    runner.on_solver_terminal(&mut scope);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.choices[0].updates.is_empty());
    assert!(trace.choices[1..].iter().all(|c| c.updates.is_empty()));
    for (index, expected) in [
        ("adaptive", "solver_request"),
        ("static", "incompatible_selector"),
        ("static", "phase_request"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            policy_of(&trace.header.resolved_phase_plan.children[index]),
            Some(expected)
        );
    }
}

#[test]
fn no_phase_static_preserves_default_construction() {
    for (policy, mode, reason) in [
        (None, "static", "not_qualified"),
        (Some(SearchPolicy::Static), "static", "solver_request"),
        (Some(SearchPolicy::Adaptive), "adaptive", "solver_request"),
    ] {
        let mut cfg = SolverConfig {
            random_seed: Some(7),
            search_policy: policy,
            termination: Some(TerminationConfig {
                step_count_limit: Some(48),
                ..Default::default()
            }),
            move_thread_count: MoveThreadCount::None,
            ..Default::default()
        };
        let limit = cfg.termination.as_ref().unwrap().step_count_limit;
        let mut runner = CompiledRuntimeRunner::compile(&mut cfg, with_repairs(vec![])).unwrap();
        let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 64])).with_seed(7);
        // This fixture invokes the runner directly, without the solver manager.
        scope.inphase_step_count_limit = limit;
        enable_work_trace(&mut scope);
        scope.start_solving();
        runner.solve(&mut scope);
        runner.on_solver_terminal(&mut scope);
        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        let plan = &trace.header.resolved_phase_plan.children[0];
        assert!(plan
            .children
            .iter()
            .any(|c| c.kind.contains("construction")));
        assert_eq!(policy_of(plan), Some((mode, reason)));
        assert_eq!(
            !trace.choices[0].updates.is_empty(),
            policy == Some(SearchPolicy::Adaptive)
        );
    }
}
#[test]
fn trace_toggle_preserves_solution_and_reports_committed_choices() {
    for workers in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
        cfg.search_policy = Some(SearchPolicy::Adaptive);
        cfg.move_thread_count = workers;
        let run = |trace| {
            let mut runner = CompiledRuntimeRunner::compile(
                &mut cfg.clone(),
                with_repairs(vec![ConflictRepair::new("empty", |_, _| vec![])]),
            )
            .unwrap();
            let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 64])).with_seed(7);
            if trace {
                enable_work_trace(&mut scope);
            }
            scope.start_solving();
            runner.solve(&mut scope);
            (
                scope.working_solution().workers.clone(),
                scope.stats().snapshot().candidate_trace,
            )
        };
        let (solution, report) = run(true);
        let (silent, absent) = run(false);
        assert_eq!(solution, silent);
        assert!(absent.is_none());
        let trace = report.unwrap();
        let choices: Vec<crate::SearchChoiceOutcome> =
            trace.search_choices().filter(|row| row.node == 2).collect();
        assert_eq!(choices.len(), 2);
        assert_eq!(
            (choices[0].node, choices[0].lane, choices[1].lane),
            (2, 0, 1)
        );
        assert_eq!((choices[0].commits, choices[1].commits), (48, 0));
        assert!(choices[0].work.scores >= 48);
        assert!(choices[1].attempts > 0);
        let (a, total) = choices[0].final_share.unwrap();
        let (b, other) = choices[1].final_share.unwrap();
        assert_eq!(total, other);
        assert_eq!(u128::from(a) + u128::from(b), total);
        assert!(a > b);
    }
}
#[test]
fn candidate_count_rejects_providers_hidden_inside_a_union() {
    use solverforge_config::UnionWeighting;
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    let inner = phase.move_selector.take().unwrap();
    phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
        UnionMoveSelectorConfig {
            weighting: Some(UnionWeighting::CandidateCount),
            selection_order: Some(UnionSelectionOrder::Random),
            selectors: vec![
                inner,
                MoveSelectorConfig::ChangeMoveSelector(Default::default()),
            ],
            ..Default::default()
        },
    ));
    let result = CompiledRuntimeRunner::compile(
        &mut cfg,
        with_repairs(vec![ConflictRepair::new("empty", |_, _| {
            panic!("a size probe called the provider")
        })]),
    );
    let Err(error) = result else {
        panic!("accepted a provider with no static count")
    };
    assert!(
        error.to_string().contains("statically countable"),
        "{error}"
    );
}
#[test]
fn fixed_outer_order_does_not_freeze_an_omitted_inner_order() {
    for order in [
        UnionSelectionOrder::Sequential,
        UnionSelectionOrder::RoundRobin,
        UnionSelectionOrder::RotatingRoundRobin,
    ] {
        let mut cfg = union_config(order);
        cfg.search_policy = Some(SearchPolicy::Adaptive);
        cfg.move_thread_count = MoveThreadCount::None;
        let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
            unreachable!()
        };
        let Some(MoveSelectorConfig::UnionMoveSelector(parent)) = &mut phase.move_selector else {
            unreachable!()
        };
        parent.selectors[0] = MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
            selectors: vec![
                MoveSelectorConfig::ChangeMoveSelector(Default::default()),
                branch("empty"),
            ],
            ..Default::default()
        });
        let text = cfg.canonical_toml();
        let mut parsed = SolverConfig::from_toml_str(&text).unwrap();
        assert_eq!(parsed.canonical_toml(), text);
        let serial = solve(parsed.clone());
        assert_eq!(serial.commits, 48);
        assert!(serial.shares.last().unwrap().iter().all(Option::is_none));
        assert!(!serial.updates.is_empty());
        assert!(serial.updates.iter().all(|(node, _)| *node == 2));
        assert!(serial.shares[2].iter().all(Option::is_some));
        parsed.move_thread_count = MoveThreadCount::Count(4.try_into().unwrap());
        let parallel = solve(parsed.clone());
        assert_eq!(serial.consumed, parallel.consumed);
        assert_eq!(serial.updates, parallel.updates);
        parsed.search_policy = Some(SearchPolicy::Static);
        let frozen = solve(parsed);
        assert!(frozen.updates.is_empty());
        assert!(frozen.shares.iter().flatten().all(Option::is_none));
        assert_ne!(serial.consumed, frozen.consumed);
    }
}
#[test]
fn consecutive_repairs_on_the_same_row_keep_direct_credit() {
    fn chain(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
        let worker = ScalarTarget::from_descriptor_index(0, "worker");
        match plan.workers[0] {
            Some(n @ 0..=1) => vec![RepairCandidate::new(
                "advance",
                vec![worker.set(0, Some(n + 1))],
            )],
            _ => vec![],
        }
    }
    let run = |threads| {
        let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
        cfg.search_policy = Some(SearchPolicy::Adaptive);
        cfg.move_thread_count = threads;
        let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
            unreachable!()
        };
        let Some(MoveSelectorConfig::UnionMoveSelector(u)) = &mut phase.move_selector else {
            unreachable!()
        };
        u.selectors = vec![branch("left"), branch("right")];
        let mut runner = CompiledRuntimeRunner::compile(
            &mut cfg,
            with_repairs(vec![
                ConflictRepair::new("left", chain),
                ConflictRepair::new("right", chain),
            ]),
        )
        .unwrap();
        let workers = [0, 0, 0, 0, 0, 1, 1, 2].into_iter().map(Some).collect();
        let mut scope = SolverScope::new(ShiftDirector::new(workers)).with_seed(7);
        enable_work_trace(&mut scope);
        scope.start_solving();
        runner.solve(&mut scope);
        assert_eq!(scope.working_solution().workers[0], Some(2));
        scope
            .stats()
            .snapshot()
            .candidate_trace
            .unwrap()
            .choices
            .remove(0)
    };
    let direct = run(MoveThreadCount::None);
    let parallel = run(MoveThreadCount::Count(2.try_into().unwrap()));
    assert_eq!(direct.commits, 2);
    assert_eq!(direct.shares[2], [Some((1, 2)); 2]);
    assert_eq!(parallel.shares, direct.shares);
    assert_eq!(parallel.consumed, direct.consumed);
    assert_eq!(parallel.nodes[2][0].direct_gain, 4);
    assert_eq!(parallel.nodes[2][1].direct_gain, 4);
}
