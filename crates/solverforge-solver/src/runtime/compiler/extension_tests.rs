use crate::builder::search::custom::NoDynamicExtensions;
use crate::builder::search::custom::NoTypedExtensions;
use std::any::TypeId;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use solverforge_config::{
    CustomPhaseConfig, MoveThreadCount, PartitionedSearchConfig, PhaseConfig, SolverConfig,
};
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;

use super::{
    compile_runtime_graph, CompiledRuntimeExecutor, CompiledRuntimeExtension, CompiledRuntimePhase,
    PreparedRuntimePhase, RuntimeCompileErrorKind, RuntimeExtensionKind, RuntimeGraphInput,
};
use crate::builder::{CustomSearchPhase, RuntimeModel, SearchContext};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::scope::{ProgressCallback, SolverScope};

static EXTENSION_BUILD_CALLS: AtomicUsize = AtomicUsize::new(0);
static EXTENSION_BUILD_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug)]
struct Plan {
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[derive(Debug)]
struct MarkerExtension;

#[derive(Debug)]
struct MarkerPartitioner;

impl crate::phase::partitioned::SolutionPartitioner<Plan> for MarkerPartitioner {
    fn partition(&self, solution: &Plan) -> Vec<Plan> {
        vec![solution.clone()]
    }

    fn merge(&self, original: &Plan, _partitions: Vec<Plan>) -> Plan {
        original.clone()
    }
}

impl CustomSearchPhase<Plan> for MarkerExtension {
    fn solve<D, ProgressCb>(&mut self, _solver_scope: &mut SolverScope<'_, Plan, D, ProgressCb>)
    where
        D: solverforge_scoring::Director<Plan>,
        ProgressCb: ProgressCallback<Plan>,
    {
    }
}

fn context(seed: Option<u64>) -> SearchContext<Plan> {
    SearchContext::new(
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        RuntimeModel::new(Vec::new()),
        seed,
    )
    .expect("search context should bind")
}

/// Test-only reference meter. The direct executor accepts the same
/// cross-entity metric shape as typed model authoring; it does not require a
/// second ListPositionDistanceMeter implementation.
#[derive(Clone, Debug)]
struct ExtensionMeter;

impl CrossEntityDistanceMeter<Plan> for ExtensionMeter {
    fn distance(&self, _: &Plan, _: usize, _: usize, _: usize, _: usize) -> f64 {
        0.0
    }
}

fn extension_context(
    seed: Option<u64>,
) -> SearchContext<Plan, usize, ExtensionMeter, ExtensionMeter> {
    SearchContext::new(
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        RuntimeModel::new(Vec::new()),
        seed,
    )
    .expect("search context should bind")
}

fn custom(name: &str) -> PhaseConfig {
    PhaseConfig::Custom(CustomPhaseConfig {
        name: name.to_string(),
    })
}

fn partitioned(name: Option<&str>) -> PhaseConfig {
    PhaseConfig::PartitionedSearch(PartitionedSearchConfig {
        partitioner: name.map(str::to_string),
        thread_count: MoveThreadCount::Count(std::num::NonZeroUsize::new(3).unwrap()),
        log_progress: true,
        child_phases: vec![custom("repair")],
        termination: None,
    })
}

#[test]
fn typed_extensions_lower_names_without_invoking_builders_and_freeze_config() {
    let _guard = EXTENSION_BUILD_LOCK.lock().expect("test lock");
    EXTENSION_BUILD_CALLS.store(0, Ordering::SeqCst);
    let mut config = SolverConfig {
        random_seed: Some(41),
        phases: vec![custom("repair"), partitioned(Some("by_task"))],
        ..SolverConfig::default()
    };
    let declaration = context(config.resolved_random_seed())
        .defaults()
        .phase("repair", |_| {
            EXTENSION_BUILD_CALLS.fetch_add(1, Ordering::SeqCst);
            MarkerExtension
        })
        .partitioner("by_task", |_context| {
            EXTENSION_BUILD_CALLS.fetch_add(1, Ordering::SeqCst);
            MarkerPartitioner
        });
    let (context, extensions) = declaration.into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);

    let graph = compile_runtime_graph(&config, input)
        .expect("registered typed extensions compile into graph declarations");
    assert_eq!(EXTENSION_BUILD_CALLS.load(Ordering::SeqCst), 0);
    assert_eq!(graph.context().seed(), Some(41));
    assert_eq!(graph.phases().len(), 2);
    assert!(matches!(
        &graph.phases()[0],
        CompiledRuntimePhase::Extension(CompiledRuntimeExtension::Custom)
    ));
    assert!(matches!(
        &graph.phases()[1],
        CompiledRuntimePhase::Extension(CompiledRuntimeExtension::Partitioned)
    ));
    let PhaseConfig::Custom(custom) = &graph.config().phases[0] else {
        panic!()
    };
    assert_eq!(custom.name, "repair");
    let PhaseConfig::PartitionedSearch(frozen) = &graph.config().phases[1] else {
        panic!()
    };
    assert_eq!(frozen.partitioner.as_deref(), Some("by_task"));
    assert_eq!(
        frozen.thread_count,
        MoveThreadCount::Count(std::num::NonZeroUsize::new(3).unwrap())
    );
    assert!(frozen.log_progress);
    assert_eq!(frozen.child_phases.len(), 1);

    let PhaseConfig::PartitionedSearch(live) = &mut config.phases[1] else {
        panic!("test configuration should retain its partitioned phase");
    };
    live.partitioner = Some("mutated_after_compile".to_string());
    live.thread_count = MoveThreadCount::None;
    assert_eq!(frozen.partitioner.as_deref(), Some("by_task"));
    assert_eq!(
        frozen.thread_count,
        MoveThreadCount::Count(std::num::NonZeroUsize::new(3).unwrap())
    );
}

#[test]
fn typed_extensions_instantiate_fresh_once_per_solve_after_graph_compilation() {
    let _guard = EXTENSION_BUILD_LOCK.lock().expect("test lock");
    EXTENSION_BUILD_CALLS.store(0, Ordering::SeqCst);
    let config = SolverConfig {
        phases: vec![custom("repair")],
        ..SolverConfig::default()
    };
    let declaration = extension_context(config.resolved_random_seed())
        .defaults()
        .phase("repair", |_| {
            EXTENSION_BUILD_CALLS.fetch_add(1, Ordering::SeqCst);
            MarkerExtension
        });
    let (context, extensions) = declaration.into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);
    let graph = compile_runtime_graph(&config, input)
        .expect("registered typed extension compiles without builder work");
    assert_eq!(EXTENSION_BUILD_CALLS.load(Ordering::SeqCst), 0);

    let executor = CompiledRuntimeExecutor::new(graph);
    let first = executor
        .instantiate()
        .expect("first solve instantiates the declared extension");
    assert_eq!(EXTENSION_BUILD_CALLS.load(Ordering::SeqCst), 1);
    assert!(matches!(
        first.phases.as_slice(),
        [PreparedRuntimePhase::Extension(_)]
    ));

    let second = executor
        .instantiate()
        .expect("each solve gets one fresh declared extension instance");
    assert_eq!(EXTENSION_BUILD_CALLS.load(Ordering::SeqCst), 2);
    assert!(matches!(
        second.phases.as_slice(),
        [PreparedRuntimePhase::Extension(_)]
    ));
}

#[test]
fn typed_extension_name_errors_are_precise() {
    let missing_custom = SolverConfig {
        phases: vec![custom("")],
        ..SolverConfig::default()
    };
    let error = compile_runtime_graph(
        &missing_custom,
        RuntimeGraphInput::new(context(missing_custom.random_seed), NoTypedExtensions),
    )
    .expect_err("an empty custom extension name is invalid");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::MissingCustomExtensionName
    ));

    let unknown_custom = SolverConfig {
        phases: vec![custom("missing")],
        ..SolverConfig::default()
    };
    let error = compile_runtime_graph(
        &unknown_custom,
        RuntimeGraphInput::new(context(unknown_custom.random_seed), NoTypedExtensions),
    )
    .expect_err("unregistered typed custom name is invalid");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::UnregisteredTypedCustomExtension { ref name }
            if name == "missing"
    ));

    let missing_partitioner = SolverConfig {
        phases: vec![partitioned(None)],
        ..SolverConfig::default()
    };
    let error = compile_runtime_graph(
        &missing_partitioner,
        RuntimeGraphInput::new(context(missing_partitioner.random_seed), NoTypedExtensions),
    )
    .expect_err("a partitioned extension needs an explicit partitioner name");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::MissingPartitionerName
    ));

    let unknown_partitioner = SolverConfig {
        phases: vec![partitioned(Some("missing"))],
        ..SolverConfig::default()
    };
    let error = compile_runtime_graph(
        &unknown_partitioner,
        RuntimeGraphInput::new(context(unknown_partitioner.random_seed), NoTypedExtensions),
    )
    .expect_err("unregistered typed partitioner is invalid");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::UnregisteredTypedPartitioner { ref name }
            if name == "missing"
    ));
}

#[test]
fn dynamic_extensions_reject_without_any_extension_builder_work() {
    let custom_config = SolverConfig {
        phases: vec![custom("repair")],
        ..SolverConfig::default()
    };
    let error = compile_runtime_graph(
        &custom_config,
        RuntimeGraphInput::new(context(custom_config.random_seed), NoDynamicExtensions),
    )
    .expect_err("dynamic custom extensions are not emulated");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::UnsupportedDynamicExtension {
            extension: RuntimeExtensionKind::Custom
        }
    ));

    let partitioned_config = SolverConfig {
        phases: vec![partitioned(Some("by_task"))],
        ..SolverConfig::default()
    };
    let error = compile_runtime_graph(
        &partitioned_config,
        RuntimeGraphInput::new(context(partitioned_config.random_seed), NoDynamicExtensions),
    )
    .expect_err("dynamic partitioned extensions are not emulated");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::UnsupportedDynamicExtension {
            extension: RuntimeExtensionKind::Partitioned
        }
    ));
}

#[test]
fn compiler_rejects_a_context_seed_that_diverges_from_config() {
    let config = SolverConfig {
        random_seed: Some(41),
        ..SolverConfig::default()
    };
    let error = compile_runtime_graph(
        &config,
        RuntimeGraphInput::new(context(Some(42)), NoTypedExtensions),
    )
    .expect_err("config remains authoritative for extension context seed");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::ContextSeedMismatch {
            config_seed: Some(41),
            context_seed: Some(42),
        }
    ));
}

#[test]
#[should_panic(expected = "custom phase `repair` was registered more than once")]
fn typed_extension_registry_rejects_duplicate_names_before_compilation() {
    let _ = context(None)
        .defaults()
        .phase("repair", |_| MarkerExtension)
        .phase("repair", |_| MarkerExtension);
}

#[test]
fn partition_child_phases_compile_with_their_path() {
    let config = SolverConfig {
        phases: vec![PhaseConfig::PartitionedSearch(PartitionedSearchConfig {
            partitioner: Some("by_task".to_string()),
            child_phases: vec![custom("repair"), custom("missing")],
            ..PartitionedSearchConfig::default()
        })],
        ..SolverConfig::default()
    };
    let declaration = context(config.random_seed)
        .defaults()
        .phase("repair", |_| MarkerExtension)
        .partitioner("by_task", |_| MarkerPartitioner);
    let (context, extensions) = declaration.into_runtime_parts();
    let error = compile_runtime_graph(&config, RuntimeGraphInput::new(context, extensions))
        .expect_err("an unregistered child phase is a compile error");
    assert_eq!(error.path, "phases[0].partitioned_search.child_phases[1]");
    assert!(matches!(
        error.kind,
        RuntimeCompileErrorKind::UnregisteredTypedCustomExtension { ref name } if name == "missing"
    ));
}

#[test]
fn partitioned_termination_rejects_limits_on_the_merged_score() {
    for (key, toml) in [
        ("best_score_limit", "best_score_limit = \"0\""),
        (
            "unimproved_step_count_limit",
            "unimproved_step_count_limit = 5",
        ),
        (
            "unimproved_seconds_spent_limit",
            "unimproved_seconds_spent_limit = 5",
        ),
    ] {
        let config = SolverConfig::from_toml_str(&format!(
            "[[phases]]\ntype = \"partitioned_search\"\npartitioner = \"by_task\"\n\
             [phases.termination]\nstep_count_limit = 3\n{toml}\n"
        ))
        .expect("the test config parses");
        let declaration = context(config.random_seed)
            .defaults()
            .partitioner("by_task", |_| MarkerPartitioner);
        let (context, extensions) = declaration.into_runtime_parts();
        let error = compile_runtime_graph(&config, RuntimeGraphInput::new(context, extensions))
            .expect_err("a partition cannot check a merged-score limit");
        assert_eq!(
            error.path,
            format!("phases[0].partitioned_search.termination.{key}")
        );
        assert!(matches!(
            error.kind,
            RuntimeCompileErrorKind::InvalidValue { .. }
        ));
    }
}

#[test]
fn a_partitioned_runner_keeps_its_declaration_for_child_phases() {
    use super::executor::CompiledRuntimePhaseRunner;
    use super::input::RunnerSource;
    let runner = |phases: Vec<PhaseConfig>| {
        let config = SolverConfig {
            phases,
            ..SolverConfig::default()
        };
        use crate::builder::context::scalar_access::ScalarSlotRef;
        use crate::{ScalarVariableSlot, ValueSource, VariableSlot};
        let variables = vec![VariableSlot::Scalar(ScalarVariableSlot::new(
            0,
            0,
            "Task",
            |_| 0,
            "worker",
            |_, _, _| None,
            |_, _, _, _| {},
            ValueSource::Empty,
            false,
        ))];
        let VariableSlot::Scalar(slot) = &variables[0] else {
            panic!()
        };
        let original = std::ptr::from_ref(slot);
        let context: SearchContext<Plan> = SearchContext::new(
            SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
            RuntimeModel::new(variables)
                .with_conflict_repairs(vec![crate::ConflictRepair::new("hard", |_, _| Vec::new())]),
            config.resolved_random_seed(),
        )
        .unwrap();
        let repairs = context.model().runtime_provider_registry().static_repairs();
        assert_eq!(repairs.len(), 1);
        let storage = repairs.as_ptr();
        let declaration = context
            .defaults()
            .phase("repair", |_| MarkerExtension)
            .partitioner("by_task", |_| MarkerPartitioner);
        let (context, extensions) = declaration.into_runtime_parts();
        let graph = compile_runtime_graph(&config, RuntimeGraphInput::new(context, extensions))
            .expect("registered extensions compile");
        let runner = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph))
            .expect("the runner prepares");
        assert_eq!(
            runner
                .source_for_test()
                .providers()
                .registry
                .static_repairs()
                .as_ptr(),
            storage
        );
        let ScalarSlotRef::Static(slot) = runner.source_for_test().providers().frozen_slot(0)
        else {
            panic!()
        };
        assert!(std::ptr::eq(original, slot));
        runner
    };

    let ordinary = runner(vec![custom("repair")]);
    assert!(matches!(
        ordinary.source_for_test(),
        RunnerSource::Providers(_)
    ));
    let parent = runner(vec![custom("repair"), partitioned(Some("by_task"))]);
    assert_ne!(
        ordinary
            .source_for_test()
            .providers()
            .registry
            .static_repairs()
            .as_ptr(),
        parent
            .source_for_test()
            .providers()
            .registry
            .static_repairs()
            .as_ptr()
    );
    let RunnerSource::Declaration(input) = parent.source_for_test() else {
        panic!("a partitioned phase must retain its declaration");
    };
    let config = SolverConfig {
        phases: vec![custom("repair")],
        ..SolverConfig::default()
    };
    let graph = compile_runtime_graph(&config, input.as_ref()).unwrap();
    let child = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let RunnerSource::Providers(registry) = child.source_for_test() else {
        panic!("a non-partitioned child only needs its parent's registry");
    };
    assert!(std::ptr::eq(
        *registry,
        parent.source_for_test().providers()
    ));
}
