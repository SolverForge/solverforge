//! Compare the complete compiled pull stream, not just the winning move label.
use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::planning::ScalarGroup;
use crate::stats::{
    AppliedMoveTelemetry, CandidatePullTelemetry, CandidateTraceDisposition, CandidateTraceIdentity,
};
use solverforge_config::{
    CartesianProductConfig, MoveThreadCount, SearchPolicy, UnionMoveSelectorConfig,
    UnionSelectionOrder,
};
use std::sync::mpsc;

type Rows = [Option<usize>; 3];

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    Edit(usize, usize, Option<usize>),
    Score(Rows, HardSoftScore),
    Restore(Rows, Option<HardSoftScore>),
    Replica,
}

#[derive(Debug, Clone)]
pub(super) struct Recorder(mpsc::Sender<Event>);

impl Recorder {
    pub(super) fn replica(&self) -> Self {
        self.0.send(Event::Replica).unwrap();
        Self(self.0.clone())
    }

    pub(super) fn edit(&self, descriptor: usize, row: usize, plan: &Shifts) {
        self.0
            .send(Event::Edit(descriptor, row, plan.workers[row]))
            .unwrap();
    }

    pub(super) fn scored(&self, plan: &Shifts) {
        self.0
            .send(Event::Score(rows(plan), plan.score.unwrap()))
            .unwrap();
    }

    pub(super) fn restored(&self, plan: &Shifts) {
        self.0.send(Event::Restore(rows(plan), plan.score)).unwrap();
    }
}

fn rows(plan: &Shifts) -> Rows {
    plan.workers.as_slice().try_into().unwrap()
}

#[derive(Debug, PartialEq)]
struct Outcome {
    pulls: Vec<CandidatePullTelemetry>,
    commits: Vec<AppliedMoveTelemetry>,
    workers: Rows,
    score: HardSoftScore,
}

fn solve(
    cfg: &SolverConfig,
    context: SearchContext<Shifts, usize, Meter, Meter>,
    initial: Rows,
) -> (Outcome, Vec<Event>) {
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg.clone(), context).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut director = ShiftDirector::new(initial.into());
    director.recorder = Some(Recorder(tx));
    let mut scope = SolverScope::new(director).with_seed(cfg.random_seed.unwrap());
    enable_trace(&mut scope, 4096);
    scope.start_solving();
    runner.solve(&mut scope);
    runner.on_solver_terminal(&mut scope);
    let stats = scope.stats().snapshot();
    let trace = stats.candidate_trace.unwrap();
    assert!(
        trace.is_complete(),
        "{} missing identities in {} pulls",
        trace.unencoded_identity_count,
        trace.total_pulls
    );
    assert!(!stats.applied_move_trace.is_empty());
    assert_eq!(
        trace
            .pulls
            .iter()
            .filter(|p| p.dispositions.contains(&CandidateTraceDisposition::Applied))
            .count() as u64,
        stats.step_count
    );
    let plan = scope.working_solution();
    let outcome = Outcome {
        pulls: trace.pulls,
        commits: stats.applied_move_trace,
        workers: rows(plan),
        score: hard_score(plan),
    };
    let mut events: Vec<_> = rx.try_iter().collect();
    assert!(events
        .iter()
        .any(|e| matches!(e, Event::Restore(_, Some(_)))));
    assert!(events.iter().any(|e| matches!(e, Event::Edit(..))));
    assert!(events.iter().any(|e| matches!(e, Event::Score(..))));
    let parallel = cfg.move_thread_count != MoveThreadCount::None;
    assert_eq!(events.contains(&Event::Replica), parallel);
    // Only the coordinator's pull identities and dispositions are ordered in
    // parallel. Compare every worker callback with multiplicity, not wall time.
    if parallel {
        events.sort_unstable();
    }
    (outcome, events)
}

fn compare(
    mut cfg: SolverConfig,
    context: fn() -> SearchContext<Shifts, usize, Meter, Meter>,
    initial: Rows,
) -> (Outcome, Vec<Event>) {
    cfg.move_thread_count = MoveThreadCount::None;
    let serial = solve(&cfg, context(), initial);
    cfg.search_policy = Some(SearchPolicy::Static);
    assert_eq!(serial, solve(&cfg, context(), initial));
    rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap()
        .install(|| {
            cfg.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
            let parallel = solve(&cfg, context(), initial);
            cfg.search_policy = None;
            assert_eq!(parallel, solve(&cfg, context(), initial));
            assert_eq!(serial.0, parallel.0);
        });
    serial
}

fn search(selector: Option<MoveSelectorConfig>, steps: u64) -> SolverConfig {
    let mut cfg = config();
    let PhaseConfig::LocalSearch(ls) = &mut cfg.phases[0] else {
        unreachable!()
    };
    ls.move_selector = selector;
    ls.termination.as_mut().unwrap().step_count_limit = Some(steps);
    cfg
}

#[test]
fn omitted_selector_preserves_seeded_trials_and_winners() {
    let initial = [Some(0); 3];
    let (outcome, _) = compare(search(None, 2), || with_repairs(vec![]), initial);
    assert_eq!(outcome.commits.len(), 2);
    let mut other = search(None, 2);
    other.random_seed = Some(19);
    other.move_thread_count = MoveThreadCount::None;
    let (changed, _) = solve(&other, seeded_repairs(other.random_seed, vec![]), initial);
    assert_ne!(outcome.pulls, changed.pulls);
    assert_eq!(outcome.score, HardSoftScore::of(0, 0));
}

fn providers() -> SearchContext<Shifts, usize, Meter, Meter> {
    with_repairs(vec![
        ConflictRepair::new("left", |_, _| repairs_for(0)),
        ConflictRepair::new("right", |_, _| repairs_for(1)),
        ConflictRepair::new("disabled", |_, _| panic!("disabled provider opened")),
    ])
}

#[test]
fn static_trace_detects_child_swap() {
    assert_trial_order(branch("left"), branch("right"));
}

#[test]
fn disabled_provider_is_never_opened() {
    let nested = MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
        weighting: Some(solverforge_config::UnionWeighting::Fixed),
        weights: vec![0, 1],
        selectors: vec![branch("disabled"), branch("left")],
        ..Default::default()
    });
    assert_trial_order(nested, branch("right"));
}

fn assert_trial_order(first: MoveSelectorConfig, second: MoveSelectorConfig) {
    let union = |selectors| {
        MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
            selection_order: Some(UnionSelectionOrder::Sequential),
            selectors,
            ..Default::default()
        })
    };
    let start = [Some(0), Some(0), Some(1)];
    let (outcome, events) = compare(
        search(Some(union(vec![first, second])), 1),
        providers,
        start,
    );
    assert_eq!(outcome.pulls.len(), 2);
    let trials: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Restore(workers, score) => {
                assert_eq!((*workers, *score), (start, Some(HardSoftScore::of(-1, 0))));
                None
            }
            Event::Edit(_, row, Some(2)) => Some(*row),
            _ => None,
        })
        .collect();
    assert_eq!(&trials[..2], &[0, 1]);
    assert_eq!(outcome.score, HardSoftScore::of(0, 0));
}

#[test]
fn cartesian_right_observes_left_preview_and_rolls_back() {
    let selector = MoveSelectorConfig::CartesianProductMoveSelector(CartesianProductConfig {
        selectors: vec![branch("left"), branch("right")],
        ..Default::default()
    });
    let (outcome, events) = compare(
        search(Some(selector), 1),
        || {
            with_repairs(vec![
                ConflictRepair::new("left", |_, _| repairs_for(0)),
                ConflictRepair::new("right", |plan: &Shifts, _| {
                    assert_eq!(plan.workers[0], Some(2));
                    let worker = ScalarTarget::from_descriptor_index(0, "worker");
                    vec![RepairCandidate::new("move", vec![worker.set(1, Some(1))])]
                }),
            ])
        },
        [Some(0); 3],
    );
    assert!(
        matches!(&outcome.pulls[0].identity, Some(CandidateTraceIdentity::Composite(pair)) if pair.children.len()==2)
    );
    assert_eq!(outcome.workers, [Some(2), Some(1), Some(0)]);
    assert!(events.contains(&Event::Restore(
        [Some(0); 3],
        Some(HardSoftScore::of(-3, 0))
    )));
}

#[test]
fn required_construction_then_omitted_grouped_search() {
    let cfg = SolverConfig::from_toml_str(
        r#"
random_seed = 7
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "first_fit"
construction_obligation = "assign_when_candidate_exists"
group_name = "assignment"
[[phases]]
type = "local_search"
[phases.forager]
type = "best_score"
[phases.termination]
step_count_limit = 3
"#,
    )
    .unwrap();
    let (outcome, _) = compare(
        cfg,
        || {
            let slot = shift_slot().with_candidate_values(|plan, _, _| &plan.candidates);
            let groups = bind_scalar_groups(
                vec![ScalarGroup::assignment(
                    "assignment",
                    ScalarTarget::from_descriptor_index(0, "worker"),
                )
                .with_required_entity(|_: &Shifts, _| true)],
                &[slot],
            );
            SearchContext::new(
                descriptor(),
                RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups),
                Some(7),
            )
            .unwrap()
        },
        [None; 3],
    );
    assert_eq!(outcome.commits.len(), 3);
    assert!(outcome.workers.iter().all(Option::is_some));
    assert_eq!(outcome.score, HardSoftScore::of(0, 0));
}
