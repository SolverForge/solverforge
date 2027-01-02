use super::super::support::{config, static_slot_for};
use super::*;
use crate::heuristic::selector::move_selector::SearchBias;
use crate::heuristic::selector::move_selector::SearchBias::*;

fn prefix(kind: ListLeafKind, bias: SearchBias, enabled: bool, seed: u64) -> Vec<(String, usize)> {
    let d = director(initial_plan());
    let selector = selector(kind, config(kind), static_slot_for(kind));
    let mut state = selector.selector.new_stream_state();
    let mut context = MoveStreamContext::new(3, seed, None).with_adaptive_defaults(enabled);
    context.bias = bias;
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        context,
    );
    let mut moves = Vec::new();
    while let Some(m) = cursor.next_owned_candidate(d.working_solution()) {
        let identity = format!("{:?}", m.candidate_trace_identity().unwrap());
        let size = match m.into_recipe() {
            RuntimeListRecipe::Ruin { sources, .. } => sources.position_count(),
            _ => 0,
        };
        moves.push((identity, size));
        assert!(moves.len() < 500);
    }
    assert!(cursor.next_owned_candidate(d.working_solution()).is_none());
    moves
}

#[test]
fn plateau_reorders_without_removing_moves() {
    for kind in [ListLeafKind::NearbyChange, ListLeafKind::NearbySwap] {
        let mut baseline = prefix(kind, Ordinary, true, 3);
        let mut broad = prefix(kind, Broaden, true, 3);
        assert_ne!(baseline[0], broad[0]);
        assert_eq!(baseline, prefix(kind, Escape, false, 3));
        assert_eq!(baseline, prefix(kind, Focus(9, 1), true, 3));
        let mut focused = prefix(kind, Focus(0, 1), true, 3);
        assert_ne!(baseline[0], focused[0]);
        baseline.sort();
        broad.sort();
        focused.sort();
        assert_eq!(baseline, broad);
        assert_eq!(baseline, focused);
    }
}
#[test]
fn plateau_reconstruction_stays_bounded() {
    for seed in 0..16 {
        let moves = prefix(ListLeafKind::Ruin, Escape, true, seed);
        assert_eq!(moves.len(), 3);
        assert_eq!(moves[0].1, 2);
        assert_eq!(
            prefix(ListLeafKind::Ruin, Escape, false, seed),
            prefix(ListLeafKind::Ruin, Ordinary, false, seed)
        );
    }
}

mod recovery;

fn run<D: solverforge_scoring::Director<ListPlan>>(
    scope: &mut crate::scope::SolverScope<'_, ListPlan, D>,
    freeze: bool,
    threads: solverforge_config::MoveThreadCount,
    steps: u64,
) -> crate::stats::CandidateTraceTelemetry {
    run_configured(
        scope,
        freeze,
        threads,
        steps,
        solverforge_config::SearchPolicy::Adaptive,
        None,
    )
}

fn run_configured<D: solverforge_scoring::Director<ListPlan>>(
    scope: &mut crate::scope::SolverScope<'_, ListPlan, D>,
    freeze: bool,
    threads: solverforge_config::MoveThreadCount,
    steps: u64,
    policy: solverforge_config::SearchPolicy,
    move_selector: Option<MoveSelectorConfig>,
) -> crate::stats::CandidateTraceTelemetry {
    use crate::__bench::CompiledRuntimeRunner;
    use crate::builder::{RuntimeModel, SearchContext, VariableSlot};
    use crate::phase::Phase;
    use crate::stats::{
        CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan,
    };
    use solverforge_config::{
        AcceptorConfig, ForagerConfig, LocalSearchConfig, PhaseConfig, SolverConfig,
        TerminationConfig,
    };
    let mut cfg = SolverConfig {
        random_seed: Some(7),
        move_thread_count: threads,
        search_policy: Some(policy),
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            move_selector,
            acceptor: Some(AcceptorConfig::LateAcceptance(Default::default())),
            forager: Some(ForagerConfig::FirstAccepted {}),
            termination: Some(TerminationConfig {
                step_count_limit: Some(steps),
                ..Default::default()
            }),
            ..Default::default()
        })],
        ..Default::default()
    };
    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let ctx = SearchContext::new(super::super::support::descriptor(), model, Some(7)).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, ctx).unwrap();
    scope.stats_mut().freeze_plateau_order = freeze;
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "plateau".into(),
            CandidateTraceExecutionPolicy::known("test", std::iter::empty::<(String, String)>()),
            CandidateTracePhasePlan::known(
                "test",
                std::iter::empty::<(String, String)>(),
                Vec::new(),
            ),
            None,
        ),
        1024,
    );
    scope.start_solving();
    runner.solve(scope);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    trace
}

// Compare identical compiled schedules up to the first changed winner.
fn trajectory(
    freeze: bool,
    threads: solverforge_config::MoveThreadCount,
) -> Vec<crate::stats::CandidatePullTelemetry> {
    use crate::scope::SolverScope;
    use crate::stats::CandidateTraceDisposition;
    let descriptor = super::super::support::descriptor();
    let scored = solverforge_scoring::ScoreDirector::with_replicas(
        initial_plan(),
        (),
        |_| (),
        &descriptor,
        |plan, index| usize::from(index == 0) * plan.routes.len(),
    );
    let mut scope = SolverScope::new(scored).with_seed(7);
    let trace = run(&mut scope, freeze, threads, 256);
    let winners: Vec<_> = trace
        .pulls
        .into_iter()
        .filter(|p| p.dispositions.contains(&CandidateTraceDisposition::Applied))
        .collect();
    assert_eq!(winners.len(), 256);
    winners
}

#[test]
fn compiled_plateau_changes_an_applied_move_with_the_same_selector() {
    use solverforge_config::MoveThreadCount;
    let active = trajectory(false, MoveThreadCount::None);
    let frozen = trajectory(true, MoveThreadCount::None);
    let first = active
        .iter()
        .zip(&frozen)
        .position(|(a, b)| a.identity != b.identity)
        .expect("breadth must change an applied move");
    assert!(first > 0);
    assert_eq!(active[..first], frozen[..first]);
    assert_eq!(active[first].selector_index, frozen[first].selector_index);
    assert!(active[first].identity.is_some());
    let parallel = trajectory(false, MoveThreadCount::Count(2.try_into().unwrap()));
    for (a, b) in active.iter().zip(&parallel) {
        assert_eq!(a.identity, b.identity);
        assert_eq!(a.selector_index, b.selector_index);
    }
}
#[test]
fn sustained_plateau_promotes_reconstruction_without_starving_other_lanes() {
    use crate::stats::CandidateTraceIdentity;
    use solverforge_config::MoveThreadCount;
    let runs = |freeze| {
        let mut counts = std::collections::BTreeMap::new();
        for winner in trajectory(freeze, MoveThreadCount::None)
            .into_iter()
            .skip(160)
        {
            let Some(CandidateTraceIdentity::Operation(op)) = winner.identity else {
                panic!("list identity required")
            };
            let lane = match op.operation.as_str() {
                "list_eliminate" | "list_chain" | "list_regional_repair" => "list_ruin".to_owned(),
                _ => op.operation,
            };
            *counts.entry(lane).or_insert(0usize) += 1;
        }
        counts
    };
    let ordinary = runs(true);
    let active = runs(false);
    assert_eq!(
        ordinary.keys().collect::<Vec<_>>(),
        active.keys().collect::<Vec<_>>()
    );
    assert!(
        active["list_ruin"] > ordinary["list_ruin"],
        "{active:?} vs {ordinary:?}"
    );
}
