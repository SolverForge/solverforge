//! A provider owns a separate scalar slot. Its shadow changes the capacity
//! of a grouped row that the provider never edits.
use super::*;
use crate::__bench::CompiledRuntimeRunner;
use crate::stats::{CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan};
use crate::{ConflictRepair, RepairCandidate, SearchContext};
use solverforge_config::{
    AcceptorConfig, ConflictRepairMoveSelectorConfig, ForagerConfig,
    GroupedScalarMoveSelectorConfig, LocalSearchConfig, MoveSelectorConfig, MoveThreadCount,
    PhaseConfig, SearchPolicy, SolverConfig, TerminationConfig, UnionMoveSelectorConfig,
    UnionSelectionOrder,
};
use solverforge_core::score::HardSoftScore;
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::IncrementalUniConstraint;

#[derive(Clone, Debug)]
struct Schedule {
    workers: Vec<Option<usize>>,
    switches: Vec<Option<usize>>,
    split: bool,
    score: Option<HardSoftScore>,
}

impl PlanningSolution for Schedule {
    type Score = HardSoftScore;
    fn score(&self) -> Option<Self::Score> {
        self.score
    }
    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
    fn update_entity_shadows(&mut self, descriptor: usize, _: usize) {
        if descriptor == 1 {
            self.update_all_shadows();
        }
    }
    fn update_all_shadows(&mut self) {
        self.split = self.switches[0] == Some(1);
    }
}

fn schedule_descriptor() -> SolutionDescriptor {
    let entity = |id,
                  name,
                  collection,
                  variable,
                  get: fn(&Schedule) -> &Vec<Option<usize>>,
                  set: fn(&mut Schedule) -> &mut Vec<Option<usize>>| {
        EntityDescriptor::new(name, TypeId::of::<Option<usize>>(), collection)
            .with_logical_id(EntityClassId(id))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                name, collection, get, set,
            )))
            .with_variable(
                VariableDescriptor::genuine(variable)
                    .with_logical_id(VariableId(id))
                    .with_allows_unassigned(true)
                    .with_value_range_type(ValueRangeType::EntityDependent)
                    .with_usize_accessors(assignment_getter, assignment_setter),
            )
    };
    SolutionDescriptor::new("Schedule", TypeId::of::<Schedule>())
        .with_entity(entity(
            0,
            "Task",
            "workers",
            "worker",
            |p| &p.workers,
            |p| &mut p.workers,
        ))
        .with_entity(entity(
            1,
            "Switch",
            "switches",
            "enabled",
            |p| &p.switches,
            |p| &mut p.switches,
        ))
}

fn run(enabled: bool, shadow: bool) -> ([Option<usize>; 2], HardSoftScore, u128) {
    let schedule = Schedule {
        workers: vec![Some(0), Some(1)],
        switches: vec![Some(usize::from(enabled))],
        split: false,
        score: None,
    };
    let candidates = |_: &Schedule, _: usize, _: usize| &[0, 1][..];
    let source_values = ValueSource::EntitySlice {
        values_for_entity: candidates,
    };
    let worker = ScalarVariableSlot::new(
        0,
        0,
        "Task",
        |p: &Schedule| p.workers.len(),
        "worker",
        |p, i, _| p.workers[i],
        |p, i, _, v| p.workers[i] = v,
        source_values,
        true,
    )
    .with_candidate_values(candidates);
    let switch = ScalarVariableSlot::new(
        1,
        0,
        "Switch",
        |p: &Schedule| p.switches.len(),
        "enabled",
        |p, i, _| p.switches[i],
        |p, i, _, v| p.switches[i] = v,
        source_values,
        true,
    );
    let mut group =
        ScalarGroup::assignment("tasks", ScalarTarget::from_descriptor_index(0, "worker"));
    if shadow {
        group = group.with_capacity_key(|p: &Schedule, row, value| {
            Some(if p.split && row == 0 {
                2 + value
            } else {
                value
            })
        });
    }
    let groups = bind_scalar_groups(vec![group], &[worker, switch]);
    let repair = ConflictRepair::new("enable", |p: &Schedule, _| {
        if p.split {
            return Vec::new();
        }
        let target = ScalarTarget::from_descriptor_index(1, "enabled");
        vec![RepairCandidate::new("enable", vec![target.set(0, Some(1))])]
    });
    let model = RuntimeModel::new(vec![
        VariableSlot::Scalar(worker),
        VariableSlot::Scalar(switch),
    ])
    .with_scalar_groups(groups)
    .with_conflict_repairs(vec![repair]);
    type Meter = DefaultCrossEntityDistanceMeter;
    let context: SearchContext<Schedule, usize, Meter, Meter> =
        SearchContext::new(schedule_descriptor(), model, Some(7)).unwrap();
    let provider =
        MoveSelectorConfig::ConflictRepairMoveSelector(ConflictRepairMoveSelectorConfig {
            selection_order: Some(SelectionOrder::Original),
            constraints: vec!["enable".into()],
            ..Default::default()
        });
    let grouped = MoveSelectorConfig::GroupedScalarMoveSelector(GroupedScalarMoveSelectorConfig {
        selection_order: Some(SelectionOrder::Random),
        selection_metric: None,
        group_name: "tasks".into(),
        value_candidate_limit: None,
        max_moves_per_step: None,
        require_hard_improvement: false,
    });
    let steps = if enabled { 1 } else { 2 };
    let mut config = SolverConfig {
        random_seed: Some(7),
        search_policy: Some(SearchPolicy::Adaptive),
        move_thread_count: MoveThreadCount::None,
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            acceptor: Some(AcceptorConfig::HillClimbing {}),
            forager: Some(ForagerConfig::BestScore {}),
            move_selector: Some(MoveSelectorConfig::UnionMoveSelector(
                UnionMoveSelectorConfig {
                    selection_order: Some(UnionSelectionOrder::Sequential),
                    selectors: vec![provider, grouped],
                    ..Default::default()
                },
            )),
            termination: Some(TerminationConfig {
                step_count_limit: Some(steps),
                ..Default::default()
            }),
            ..Default::default()
        })],
        ..Default::default()
    };
    let mut runner = CompiledRuntimeRunner::compile(&mut config, context).unwrap();
    let penalty = |name, descriptor, rows: fn(&Schedule) -> &[Option<usize>], desired, weight| {
        IncrementalUniConstraint::new(
            ConstraintRef::new("", name),
            ImpactType::Penalty,
            source(rows, ChangeSource::Descriptor(descriptor)),
            move |_: &Schedule, v: &Option<usize>| *v != Some(desired),
            move |_: &Option<usize>| weight,
            false,
        )
    };
    let constraints = (
        penalty("enable", 1, |p| &p.switches, 1, HardSoftScore::ONE_HARD),
        penalty("prefer zero", 0, |p| &p.workers, 0, HardSoftScore::ONE_SOFT),
    );
    let director =
        ScoreDirector::with_descriptor(schedule, constraints, schedule_descriptor(), |p, d| {
            if d == 0 {
                p.workers.len()
            } else {
                p.switches.len()
            }
        });
    let mut scope = SolverScope::new(director).with_seed(7);
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            "membership".into(),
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
    scope.start_solving();
    runner.solve(&mut scope);
    assert!(scope.working_solution().split);
    assert_eq!(scope.working_solution().switches, [Some(1)]);
    assert_eq!(
        scope.stats().conflict_repair_hard_improving(),
        u64::from(!enabled)
    );
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    let report = &trace.choices[0];
    assert_eq!(report.commits, if enabled { 1 } else { 2 });
    let visits = report.nodes.iter().find(|row| row.len() > 2).unwrap()[0]
        .work
        .index_rows;
    (
        scope
            .working_solution()
            .workers
            .as_slice()
            .try_into()
            .unwrap(),
        scope.calculate_score(),
        visits,
    )
}

#[test]
fn provider_commit_refreshes_shadow_dependent_membership() {
    for shadow in [false, true] {
        let (rows, score, visits) = run(false, shadow);
        let (cold_rows, cold_score, cold_visits) = run(true, shadow);
        assert_eq!(rows, [Some(0), Some(0)]);
        assert_eq!(score, HardSoftScore::of(0, 0));
        assert_eq!((rows, score), (cold_rows, cold_score));
        // Both first opens include the same penalty attribution probes. Only
        // the shadow-dependent group must revisit both rows on the second.
        assert!(cold_visits >= 2);
        assert_eq!(visits, cold_visits + if shadow { 2 } else { 0 });
    }
}
