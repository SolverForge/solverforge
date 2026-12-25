//! A configured conflict-repair solve reports every repair outcome the
//! provider cursor and the evaluation decide.

use std::any::TypeId;

use solverforge_config::{
    AcceptorConfig, ConflictRepairMoveSelectorConfig, ForagerConfig, LocalSearchConfig,
    MoveSelectorConfig, PhaseConfig, SelectionOrder, SolverConfig, TerminationConfig,
};
use solverforge_core::domain::{
    EntityClassId, EntityCollectionExtractor, EntityDescriptor, PlanningSolution,
    SolutionDescriptor, ValueRangeType, VariableDescriptor, VariableId,
};
use solverforge_core::score::HardSoftScore;
use solverforge_scoring::{ConstraintMetadata, Director};

use crate::__bench::CompiledRuntimeRunner;
use crate::builder::{RuntimeModel, ScalarVariableSlot, SearchContext, ValueSource, VariableSlot};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter;
use crate::phase::Phase;
use crate::planning::scalar::target::ScalarTarget;
use crate::scope::SolverScope;
use crate::{ConflictRepair, RepairCandidate, RepairLimits};

type Meter = DefaultCrossEntityDistanceMeter;

#[derive(Clone, Debug)]
struct Shifts {
    score: Option<HardSoftScore>,
    workers: Vec<Option<usize>>,
    candidates: Vec<usize>,
}

impl PlanningSolution for Shifts {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

/// One hard point lost per pair of shifts sharing a worker.
fn hard_score(plan: &Shifts) -> HardSoftScore {
    let mut clashes = 0;
    for (index, worker) in plan.workers.iter().enumerate() {
        clashes += plan.workers[index + 1..]
            .iter()
            .filter(|other| worker.is_some() && *other == worker)
            .count() as i64;
    }
    HardSoftScore::of(-clashes, 0)
}

/// Six raw repairs for a `[0, 0, 1]` roster, one per counted outcome:
/// a hard-improving repair, its exact repeat, an empty repair, a repair
/// editing one shift twice, a repair that changes nothing, and a repair
/// that adds clashes.
fn repairs(_: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    vec![
        RepairCandidate::new("move", vec![worker.set(0, Some(2))]),
        RepairCandidate::new("move", vec![worker.set(0, Some(2))]),
        RepairCandidate::new("empty", Vec::new()),
        RepairCandidate::new(
            "twice",
            vec![worker.set(1, Some(1)), worker.set(1, Some(2))],
        ),
        RepairCandidate::new("keep", vec![worker.set(1, Some(0))]),
        RepairCandidate::new("pile", vec![worker.set(2, Some(0))]),
    ]
}

fn descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Shifts", TypeId::of::<Shifts>()).with_entity(
        EntityDescriptor::new("Shift", TypeId::of::<Option<usize>>(), "workers")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Shift",
                "workers",
                |plan: &Shifts| &plan.workers,
                |plan: &mut Shifts| &mut plan.workers,
            )))
            .with_variable(
                VariableDescriptor::genuine("worker")
                    .with_logical_id(VariableId(0))
                    .with_allows_unassigned(true)
                    .with_value_range_type(ValueRangeType::EntityDependent)
                    .with_usize_accessors(
                        |shift| *shift.downcast_ref::<Option<usize>>().unwrap(),
                        |shift, value| *shift.downcast_mut::<Option<usize>>().unwrap() = value,
                    ),
            ),
    )
}

fn context() -> SearchContext<Shifts, usize, Meter, Meter> {
    with_repairs(vec![ConflictRepair::new("clash", repairs)])
}

fn with_repairs(
    providers: Vec<ConflictRepair<Shifts>>,
) -> SearchContext<Shifts, usize, Meter, Meter> {
    let slot = shift_slot();
    let model =
        RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_conflict_repairs(providers);
    SearchContext::new(descriptor(), model, Some(7)).expect("the test model binds")
}

fn shift_slot() -> ScalarVariableSlot<Shifts> {
    ScalarVariableSlot::new(
        0,
        0,
        "Shift",
        |plan: &Shifts| plan.workers.len(),
        "worker",
        |plan: &Shifts, entity, _| plan.workers[entity],
        |plan: &mut Shifts, entity, _, value| plan.workers[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |plan: &Shifts, _, _| &plan.candidates,
        },
        true,
    )
}

fn config() -> SolverConfig {
    SolverConfig {
        random_seed: Some(7),
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            acceptor: Some(AcceptorConfig::HillClimbing {}),
            forager: Some(ForagerConfig::BestScore {}),
            move_selector: Some(MoveSelectorConfig::ConflictRepairMoveSelector(
                ConflictRepairMoveSelectorConfig {
                    selection_order: Some(SelectionOrder::Original),
                    constraints: vec!["clash".to_string()],
                    ..ConflictRepairMoveSelectorConfig::default()
                },
            )),
            termination: Some(TerminationConfig {
                step_count_limit: Some(1),
                ..TerminationConfig::default()
            }),
            ..LocalSearchConfig::default()
        })],
        ..SolverConfig::default()
    }
}

#[test]
fn conflict_repair_solve_counts_each_outcome_where_it_is_decided() {
    let mut runner =
        CompiledRuntimeRunner::compile(&config(), context()).expect("the configuration compiles");
    let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0), Some(0), Some(1)]));
    scope.start_solving();
    runner.solve(&mut scope);

    assert_eq!(
        scope.working_solution().workers,
        [Some(2), Some(0), Some(1)]
    );
    let stats = scope.stats();
    assert_eq!(stats.step_count(), 1);
    assert_eq!(stats.conflict_repair_provider_generated(), 6);
    assert_eq!(stats.conflict_repair_duplicate_filtered(), 1);
    assert_eq!(stats.conflict_repair_illegal_filtered(), 2);
    assert_eq!(stats.conflict_repair_not_doable_filtered(), 1);
    assert_eq!(stats.conflict_repair_exposed(), 2);
    assert_eq!(stats.conflict_repair_hard_improving(), 1);
    assert_eq!(stats.moves_generated(), 2);

    let telemetry = stats.snapshot();
    assert_eq!(telemetry.conflict_repair_provider_generated, 6);
    assert_eq!(telemetry.conflict_repair_duplicate_filtered, 1);
    assert_eq!(telemetry.conflict_repair_illegal_filtered, 2);
    assert_eq!(telemetry.conflict_repair_not_doable_filtered, 1);
    assert_eq!(telemetry.conflict_repair_exposed, 2);
    assert_eq!(telemetry.conflict_repair_hard_improving, 1);
}

#[test]
fn grouped_construction_and_two_omitted_searches_execute_in_order() {
    use crate::builder::context::scalar::group::bind_scalar_groups;
    use crate::planning::ScalarGroup;
    use solverforge_config::MoveThreadCount;

    let mut config = SolverConfig::from_toml_str(
        r#"
random_seed = 7
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "first_fit"
construction_obligation = "assign_when_candidate_exists"
group_name = "assignment"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 20
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 20
"#,
    )
    .unwrap();
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        config.move_thread_count = threads;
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
        let mut runner = CompiledRuntimeRunner::compile(&config, context).unwrap();
        let mut scope = SolverScope::new(ShiftDirector::new(vec![None; 3]));
        enable_work_trace(&mut scope);
        scope.start_solving();
        runner.solve(&mut scope);
        let telemetry = scope.stats().snapshot();
        let steps: Vec<_> = telemetry.phases.iter().map(|p| p.step_count).collect();
        assert_eq!(steps, [3, 20, 20]);
        let trace = telemetry.candidate_trace.unwrap();
        assert_eq!(trace.choices.len(), 2);
        for report in &trace.choices {
            assert_eq!(report.commits, 20);
            let group = report
                .nodes
                .iter()
                .find(|row| row.len() > crate::phase::construction::grouped_scalar::FAMILY_COUNT)
                .unwrap();
            assert_eq!(
                group[0].committed,
                group[1..].iter().map(|c| c.committed).sum::<u64>()
            );
            assert!(group[0].committed > 0);
            assert!(group[1..].iter().any(|c| c.failed > 0));
        }
        assert!(scope.working_solution().workers.iter().all(Option::is_some));
        assert_eq!(
            hard_score(scope.working_solution()),
            HardSoftScore::of(0, 0)
        );
    }
}

fn enable_work_trace(scope: &mut SolverScope<'_, Shifts, ShiftDirector, ()>) {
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
        16,
    );
}

#[test]
fn same_label_different_children_and_accepted_loser_gets_no_commit() {
    use solverforge_config::{MoveThreadCount, UnionMoveSelectorConfig, UnionSelectionOrder};
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let union = |selectors| {
            MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
                selection_order: UnionSelectionOrder::Sequential,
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
            &cfg,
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
        assert_eq!(nested[1 - winner].committed, 0);
        assert_eq!(report.commits, stats.moves_applied);
        assert_eq!(report.commits, 1);
    }
}

fn branch(name: &str) -> MoveSelectorConfig {
    MoveSelectorConfig::ConflictRepairMoveSelector(ConflictRepairMoveSelectorConfig {
        constraints: vec![name.into()],
        selection_order: Some(SelectionOrder::Original),
        ..Default::default()
    })
}

fn union_solve(
    selector: MoveSelectorConfig,
    threads: solverforge_config::MoveThreadCount,
) -> Vec<Option<usize>> {
    let providers = vec![
        ConflictRepair::new("left", |_, _| repairs_for(0)),
        ConflictRepair::new("right", |_, _| repairs_for(1)),
        ConflictRepair::new("disabled", |_, _| panic!("disabled provider reached")),
    ];
    let mut config = config();
    config.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut config.phases[0] else {
        unreachable!()
    };
    phase.move_selector = Some(selector);
    phase.forager = Some(ForagerConfig::FirstAccepted {});
    let mut runner = CompiledRuntimeRunner::compile(&config, with_repairs(providers)).unwrap();
    let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0), Some(0), Some(1)]));
    enable_work_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(scope.stats().step_count(), 1);
    let stats = scope.stats().snapshot();
    let trace = stats.candidate_trace.unwrap();
    let report = &trace.choices[0];
    let root = report.nodes.last().unwrap();
    assert_eq!(report.commits, 1);
    assert_eq!(root[0].committed, 1);
    assert_eq!(root[1].attempts, 0);
    assert_eq!(root[1].speculative, stats.moves_speculative);
    assert_eq!(
        hard_score(scope.working_solution()),
        HardSoftScore::of(0, 0)
    );
    scope.working_solution().workers.clone()
}

fn repairs_for(row: usize) -> Vec<RepairCandidate<Shifts>> {
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    vec![RepairCandidate::new("move", vec![worker.set(row, Some(2))])]
}

#[test]
fn static_trace_detects_child_swap() {
    use solverforge_config::{MoveThreadCount, UnionMoveSelectorConfig, UnionSelectionOrder};
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        for (first, second, expected) in [
            ("left", "right", [Some(2), Some(0), Some(1)]),
            ("right", "left", [Some(0), Some(2), Some(1)]),
        ] {
            let selector = MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
                selection_order: UnionSelectionOrder::Sequential,
                selectors: vec![branch(first), branch(second)],
                ..Default::default()
            });
            assert_eq!(union_solve(selector, threads.clone()), expected);
        }
    }
}

#[test]
fn disabled_provider_is_never_opened() {
    use solverforge_config::{MoveThreadCount, UnionMoveSelectorConfig, UnionWeighting};
    let nested = MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
        weighting: UnionWeighting::Fixed,
        weights: vec![0, 1],
        selectors: vec![branch("disabled"), branch("left")],
        ..Default::default()
    });
    let selector = MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
        selectors: vec![nested, branch("disabled")],
        weighting: UnionWeighting::Fixed,
        weights: vec![1, 0],
        ..Default::default()
    });
    assert_eq!(
        union_solve(selector, MoveThreadCount::None),
        [Some(2), Some(0), Some(1)]
    );
}

#[derive(Clone, Debug)]
struct ShiftDirector {
    working_solution: Shifts,
    descriptor: SolutionDescriptor,
}

impl ShiftDirector {
    fn new(workers: Vec<Option<usize>>) -> Self {
        Self {
            working_solution: Shifts {
                score: None,
                workers,
                candidates: vec![0, 1, 2],
            },
            descriptor: descriptor(),
        }
    }
}

impl Director<Shifts> for ShiftDirector {
    fn working_solution(&self) -> &Shifts {
        &self.working_solution
    }

    fn working_solution_mut(&mut self) -> &mut Shifts {
        &mut self.working_solution
    }

    fn calculate_score(&mut self) -> HardSoftScore {
        let score = hard_score(&self.working_solution);
        self.working_solution.set_score(Some(score));
        score
    }

    fn solution_descriptor(&self) -> &SolutionDescriptor {
        &self.descriptor
    }

    fn fork_replica(&self) -> Option<Self> {
        Some(Self {
            working_solution: self.working_solution.clone(),
            descriptor: descriptor(),
        })
    }

    fn clone_working_solution(&self) -> Shifts {
        self.working_solution.clone()
    }

    fn before_variable_changed(&mut self, _descriptor_index: usize, _entity_index: usize) {}

    fn after_variable_changed(&mut self, _descriptor_index: usize, _entity_index: usize) {}

    fn entity_count(&self, descriptor_index: usize) -> Option<usize> {
        (descriptor_index == 0).then_some(self.working_solution.workers.len())
    }

    fn total_entity_count(&self) -> Option<usize> {
        Some(self.working_solution.workers.len())
    }

    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>> {
        Vec::new()
    }
}
