use super::support::{descriptor, initial_plan, native_slot, ListPlan};
use crate::builder::{CustomSearchPhase, RuntimeModel, SearchContext, VariableSlot};
use crate::phase::{partitioned::SolutionPartitioner, Phase};
use crate::runtime::compiler::{
    compile_runtime_graph, executor::CompiledRuntimePhaseRunner, CompiledRuntimeExecutor,
    RuntimeGraphInput,
};
use crate::scope::{ProgressCallback, SolverScope};
use crate::stats::{
    CandidateTraceDisposition, CandidateTraceExecutionPolicy, CandidateTraceHeader,
    CandidateTraceIdentity, CandidateTracePhasePlan,
};
use solverforge_config::{MoveThreadCount, SolverConfig};
use solverforge_scoring::{Director, ScoreDirector};
use std::sync::Mutex;

mod lifetime;

#[derive(Debug)]
struct Routes;
impl SolutionPartitioner<ListPlan> for Routes {
    fn partition(&self, original: &ListPlan) -> Vec<ListPlan> {
        original
            .routes
            .iter()
            .map(|route| {
                let mut child = initial_plan();
                child.elements.truncate(route.len());
                child.routes = vec![child.elements.clone()];
                child
            })
            .collect()
    }
    fn merge(&self, original: &ListPlan, parts: Vec<ListPlan>) -> ListPlan {
        let mut result = original.clone();
        for (i, p) in parts.into_iter().enumerate() {
            result.routes[i] = p.routes[0].iter().map(|&k| original.routes[i][k]).collect();
        }
        result
    }
}
#[derive(Debug, PartialEq, Eq)]
struct Decisions {
    moves: Vec<(usize, CandidateTraceIdentity)>,
    report: crate::stats::choice::WorkReport,
    route: Vec<usize>,
}
static RECORDS: Mutex<Vec<Decisions>> = Mutex::new(Vec::new());
#[derive(Debug)]
struct Record(bool);
impl CustomSearchPhase<ListPlan> for Record {
    fn solve<D: Director<ListPlan>, Cb: ProgressCallback<ListPlan>>(
        &mut self,
        scope: &mut SolverScope<'_, ListPlan, D, Cb>,
    ) {
        if self.0 {
            let empty = std::iter::empty::<(String, String)>;
            scope.enable_candidate_trace(
                CandidateTraceHeader::new(
                    "partition".into(),
                    CandidateTraceExecutionPolicy::known("child", empty()),
                    CandidateTracePhasePlan::known("child", empty(), vec![]),
                    None,
                ),
                512,
            );
            return;
        }
        let mut trace = scope.stats().snapshot().candidate_trace.unwrap();
        assert!(!trace.truncated);
        assert_eq!(trace.choices.len(), 1);
        let report = trace.choices.remove(0);
        assert_eq!(trace.pulls.last().unwrap().step_index, 47);
        assert_eq!(scope.stats().moves_applied(), report.commits);
        let moves = trace
            .pulls
            .into_iter()
            .filter(|p| p.dispositions.contains(&CandidateTraceDisposition::Applied))
            .map(|p| (p.selector_index.unwrap(), p.identity.unwrap()))
            .collect();
        RECORDS.lock().unwrap().push(Decisions {
            moves,
            report,
            route: scope.working_solution().routes[0].clone(),
        });
    }
    fn phase_type_name(&self) -> &'static str {
        "record"
    }
}
fn run(threads: &str, first: usize) -> Vec<Decisions> {
    let mut cfg = SolverConfig::from_toml_str(&format!(
        r#"
random_seed=11
search_policy="adaptive"
[[phases]]
type="partitioned_search"
partitioner="routes"
thread_count={threads}
[[phases.child_phases]]
type="custom"
name="start"
[[phases.child_phases]]
type="local_search"
[phases.child_phases.termination]
step_count_limit=48
[phases.child_phases.forager]
type="first_accepted"
[phases.child_phases.move_selector]
type="union_move_selector"
[[phases.child_phases.move_selector.selectors]]
type="list_change_move_selector"
[[phases.child_phases.move_selector.selectors]]
type="list_swap_move_selector"
[[phases.child_phases]]
type="custom"
name="end"
"#
    ))
    .unwrap();
    cfg.move_thread_count = MoveThreadCount::None;
    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let ctx = SearchContext::new(descriptor(), model, Some(11)).unwrap();
    let (context, extensions) = ctx
        .defaults()
        .partitioner("routes", |_| Routes)
        .phase("start", |_| Record(true))
        .phase("end", |_| Record(false))
        .into_runtime_parts();
    let graph = compile_runtime_graph(cfg, RuntimeGraphInput::new(context, extensions)).unwrap();
    let mut runner =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let descriptor = descriptor();
    let mut plan = initial_plan();
    plan.routes[0].truncate(first);
    plan.elements.truncate(first + 4);
    plan.routes[1] = (first..first + 4).collect();
    let scored = ScoreDirector::with_replicas(plan, (), |_| (), &descriptor, |p, _| p.routes.len());
    let mut scope = SolverScope::new(scored).with_seed(11);
    scope.start_solving();
    runner.solve(&mut scope);
    let mut records = std::mem::take(&mut *RECORDS.lock().unwrap());
    records.sort_by_key(|r| r.route.len());
    assert_eq!(records.len(), 2);
    for r in &records {
        // A step may end with no accepted candidate. Every actual winner
        // must agree with the ledger and belong to this child's lanes.
        assert_eq!(r.moves.len() as u64, r.report.commits);
        for lane in 0..2 {
            assert!(r.moves.iter().any(|(i, _)| *i == lane));
        }
        assert!(!r.report.updates.is_empty());
    }
    records
}
#[test]
fn static_partition_does_not_veto_an_adaptive_sibling() {
    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let ctx = SearchContext::new(descriptor(), model, Some(11)).unwrap();
    let (context, extensions) = ctx
        .defaults()
        .partitioner("routes", |_| Routes)
        .into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);
    let child = r#"
random_seed=11
search_policy="adaptive"
[[phases]]
type="partitioned_search"
partitioner="routes"
thread_count="none"
[[phases.child_phases]]
type="local_search"
search_policy="static"
[phases.child_phases.termination]
step_count_limit=2
[phases.child_phases.move_selector]
type="list_change_move_selector"
"#;
    let sibling = r#"
[[phases]]
type="local_search"
[phases.termination]
step_count_limit=3
[phases.move_selector]
type="union_move_selector"
[[phases.move_selector.selectors]]
type="list_change_move_selector"
[[phases.move_selector.selectors]]
type="list_swap_move_selector"
"#;
    let cfg = SolverConfig::from_toml_str(&format!("{child}{sibling}")).unwrap();
    let graph = compile_runtime_graph(cfg, &input).unwrap();
    let mut runner =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let descriptor = descriptor();
    let scored = ScoreDirector::with_replicas(
        initial_plan(),
        (),
        |_| (),
        &descriptor,
        |p, _| p.routes.len(),
    );
    let mut scope = SolverScope::new(scored).with_seed(11);
    scope.start_solving();
    runner.solve(&mut scope);
    assert!(scope.stats().moves_applied() > 0);
    runner.on_solver_terminal(&mut scope);
    let snapshot = scope.stats().snapshot();
    let plan = snapshot.resolved_phase_plan.as_ref().unwrap();
    let policy = |search: &CandidateTracePhasePlan| {
        let attribute = search.attributes.iter().find(|a| a.key == "search_policy");
        attribute.unwrap().value.clone()
    };
    let partition = &plan.children[0].children[0];
    assert!(partition.opaque && !plan.is_complete());
    assert_eq!(policy(&partition.children[0].children[0]), "static");
    assert_eq!(policy(&plan.children[1].children[0]), "adaptive");
    let only_static = SolverConfig::from_toml_str(child).unwrap();
    let error = compile_runtime_graph(only_static, &input).err().unwrap();
    assert_eq!(error.path, "search_policy");
}

#[test]
fn partition_reset_is_local() {
    let serial = run("\"none\"", 3);
    assert_eq!(serial, run("{count=2}", 3));
    let changed = run("\"none\"", 2);
    assert_ne!(serial[0], changed[0]);
    assert_eq!(serial[1], changed[1]);
}

#[test]
fn nested_partition_workers_keep_original_phase_and_limit_storage() {
    use crate::runtime::compiler::RuntimeConfig;
    use solverforge_config::PhaseConfig;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    static ROOT: AtomicUsize = AtomicUsize::new(0);
    static CHILD: AtomicUsize = AtomicUsize::new(0);
    static LEAF: AtomicUsize = AtomicUsize::new(0);
    static LIMIT: AtomicUsize = AtomicUsize::new(0);
    static CHILDREN: AtomicUsize = AtomicUsize::new(0);
    static LEAVES: AtomicUsize = AtomicUsize::new(0);

    let config = SolverConfig::from_toml_str(
        r#"
random_seed=11
search_policy="adaptive"
[termination]
seconds_spent_limit=90
step_count_limit=50
[[phases]]
type="partitioned_search"
partitioner="routes"
thread_count={count=2}
[phases.termination]
seconds_spent_limit=60
[[phases.child_phases]]
type="partitioned_search"
partitioner="routes"
thread_count="none"
[phases.child_phases.termination]
step_count_limit=20
[[phases.child_phases.child_phases]]
type="construction_heuristic"
construction_heuristic_type="list_round_robin"
[[phases.child_phases.child_phases]]
type="local_search"
[phases.child_phases.child_phases.termination]
step_count_limit=3
best_score_limit="999999"
[phases.child_phases.child_phases.acceptor]
type="late_acceptance"
[phases.child_phases.child_phases.move_selector]
type="union_move_selector"
[[phases.child_phases.child_phases.move_selector.selectors]]
type="list_change_move_selector"
[[phases.child_phases.child_phases.move_selector.selectors]]
type="list_swap_move_selector"
"#,
    )
    .unwrap();
    let PhaseConfig::PartitionedSearch(outer) = &config.phases[0] else {
        panic!()
    };
    let PhaseConfig::PartitionedSearch(inner) = &outer.child_phases[0] else {
        panic!()
    };
    let PhaseConfig::LocalSearch(search) = &inner.child_phases[1] else {
        panic!()
    };
    ROOT.store(config.phases.as_ptr().addr(), SeqCst);
    CHILD.store(outer.child_phases.as_ptr().addr(), SeqCst);
    LEAF.store(inner.child_phases.as_ptr().addr(), SeqCst);
    LIMIT.store(
        search
            .termination
            .as_ref()
            .unwrap()
            .best_score_limit
            .as_ref()
            .unwrap()
            .as_ptr()
            .addr(),
        SeqCst,
    );

    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let ctx = SearchContext::new(descriptor(), model, Some(11)).unwrap();
    let (context, extensions) = ctx
        .defaults()
        .partitioner("routes", |_| Routes)
        .into_runtime_parts();
    let mut input = RuntimeGraphInput::new(context, extensions);
    input.observe_partition = Some(|worker| {
        assert_eq!(worker.root().phases.as_ptr().addr(), ROOT.load(SeqCst));
        let bounds = worker.termination().unwrap();
        assert_eq!(bounds.seconds_spent_limit, Some(60));
        if let [PhaseConfig::PartitionedSearch(_)] = worker.phases() {
            assert_eq!(worker.phases().as_ptr().addr(), CHILD.load(SeqCst));
            assert_eq!(bounds.step_count_limit, Some(50));
            CHILDREN.fetch_add(1, SeqCst);
        } else {
            assert_eq!(worker.phases().as_ptr().addr(), LEAF.load(SeqCst));
            assert_eq!(bounds.step_count_limit, Some(20));
            let limit = worker
                .local_search(1)
                .termination
                .as_ref()
                .unwrap()
                .best_score_limit
                .as_ref()
                .unwrap();
            assert_eq!(limit.as_ptr().addr(), LIMIT.load(SeqCst));
            LEAVES.fetch_add(1, SeqCst);
        }
    });
    let graph = compile_runtime_graph(config, input).unwrap();
    let mut runner =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let descriptor = descriptor();
    let scored = ScoreDirector::with_replicas(
        initial_plan(),
        (),
        |_| (),
        &descriptor,
        |p, _| p.routes.len(),
    );
    let mut scope = SolverScope::new(scored).with_seed(11);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(CHILDREN.load(SeqCst), 2);
    assert_eq!(LEAVES.load(SeqCst), 2);
}
