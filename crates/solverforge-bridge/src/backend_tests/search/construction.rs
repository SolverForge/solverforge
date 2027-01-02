use super::*;
use crate::{
    DynamicScalarAccess, DynamicScalarAssignmentMetadata,
    DynamicScalarAssignmentMetadataCapabilities,
};
use solverforge_config::{
    ConstructionHeuristicConfig, ConstructionHeuristicType, ConstructionObligation,
    LocalSearchConfig, PhaseConfig, SearchPolicy, TerminationConfig,
};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::stream::ConstraintFactory;
use solverforge_solver::{
    DefaultCrossEntityDistanceMeter as Meter, ScalarGroupBinding, ScalarGroupLimits,
};
use std::sync::Arc;

#[derive(Clone)]
struct Tasks {
    workers: [Option<usize>; 2],
    first: [Option<usize>; 2],
    score: Option<DynamicScore>,
    policy: Option<SearchPolicy>,
    steps: u64,
}

impl PlanningSolution for Tasks {
    type Score = DynamicScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

struct Workers;

impl DynamicScalarAccess<Tasks> for Workers {
    fn entity_class(&self) -> EntityClassId {
        EntityClassId(0)
    }
    fn variable(&self) -> VariableId {
        VariableId(0)
    }
    fn entity_count(&self, tasks: &Tasks) -> usize {
        tasks.workers.len()
    }
    fn get(&self, tasks: &Tasks, row: usize) -> Option<usize> {
        tasks.workers[row]
    }
    fn set(&self, tasks: &mut Tasks, row: usize, value: Option<usize>) {
        tasks.workers[row] = value;
        // Trial undo restores the witness too. A completed plan keeps the
        // single occupied row that preceded its second placement.
        if tasks.workers.iter().any(Option::is_none) {
            tasks.first = tasks.workers;
        }
    }

    // The longer candidate list has only one legal worker.
    fn candidate_values<'a>(&self, _: &'a Tasks, row: usize) -> &'a [usize] {
        if row == 0 {
            &[0, 1]
        } else {
            &[2, 3, 4]
        }
    }

    fn value_is_legal(&self, _: &Tasks, row: usize, value: usize) -> bool {
        if row == 0 {
            value < 2
        } else {
            value == 2
        }
    }
}

impl DynamicScalarAssignmentMetadata<Tasks> for Workers {
    fn capabilities(&self) -> DynamicScalarAssignmentMetadataCapabilities {
        DynamicScalarAssignmentMetadataCapabilities {
            required_entity: true,
            ..Default::default()
        }
    }
    fn required_entity(&self, _: &Tasks, _: usize) -> bool {
        true
    }
    fn capacity_key(&self, _: &Tasks, _: usize, _: usize) -> Option<usize> {
        None
    }
    fn position_key(&self, _: &Tasks, _: usize) -> Option<i64> {
        None
    }
    fn sequence_key(&self, _: &Tasks, _: usize, _: usize) -> Option<usize> {
        None
    }
    fn entity_order_key(&self, _: &Tasks, _: usize) -> Option<i64> {
        None
    }
    fn value_order_key(&self, _: &Tasks, _: usize, _: usize) -> Option<i64> {
        None
    }
    fn assignment_edge_allowed(&self, _: &Tasks, _: usize, _: usize, _: usize, _: usize) -> bool {
        true
    }
}

impl Solvable for Tasks {
    fn solve(
        self,
        runtime: SolverRuntime<Self>,
        provenance: Option<QualifiedCandidateTraceRunProvenance>,
    ) -> RuntimeBuildResult<()> {
        let mut config = SolverConfig {
            search_policy: self.policy,
            random_seed: Some(11),
            move_thread_count: solverforge_config::MoveThreadCount::None,
            termination: Some(TerminationConfig {
                step_count_limit: Some(self.steps),
                ..Default::default()
            }),
            ..Default::default()
        };
        if self.policy.is_none() {
            config.phases = vec![
                PhaseConfig::ConstructionHeuristic(ConstructionHeuristicConfig {
                    construction_heuristic_type: ConstructionHeuristicType::FirstFit,
                    group_name: Some("fill".into()),
                    construction_obligation: ConstructionObligation::AssignWhenCandidateExists,
                    ..Default::default()
                }),
                PhaseConfig::LocalSearch(LocalSearchConfig {
                    search_policy: Some(SearchPolicy::Adaptive),
                    ..Default::default()
                }),
            ];
        }
        let descriptor = SolutionDescriptor::new("Tasks", TypeId::of::<Self>()).with_entity(
            EntityDescriptor::new("Task", TypeId::of::<Option<usize>>(), "workers")
                .with_logical_id(EntityClassId(0))
                .with_variable(
                    VariableDescriptor::genuine("worker")
                        .with_logical_id(VariableId(0))
                        .with_allows_unassigned(true)
                        .with_value_range_type(
                            solverforge_core::domain::ValueRangeType::EntityDependent,
                        ),
                ),
        );
        let slot = DynamicScalarVariableSlot::with_access(
            EntityClassId(0),
            VariableId(0),
            "Task",
            "worker",
            true,
            Arc::new(Workers),
        );
        let group = ScalarGroupBinding::dynamic_assignment(
            "fill",
            slot.clone(),
            Arc::new(Workers),
            ScalarGroupLimits::new(),
        );
        let model: RuntimeModel<Self, usize, Meter, Meter> =
            RuntimeModel::new(vec![VariableSlot::DynamicScalar(slot)])
                .with_scalar_groups(vec![group]);
        let provider = DynamicConstraintProvider {
            name: "assigned",
            constraints: |_: &Self| {
                ConstraintFactory::<Self, DynamicScore>::new()
                    .for_each(source(
                        (|s: &Self| s.workers.as_slice()) as fn(&Self) -> &[Option<usize>],
                        ChangeSource::Descriptor(0),
                    ))
                    .reward(|worker: &Option<usize>| {
                        DynamicScore::soft(i64::from(worker.is_some()))
                    })
                    .named("assigned")
            },
            analyze: |s| ScoreAnalysis {
                score: DynamicScore::soft(s.workers.iter().flatten().count() as i64),
                constraints: vec![],
            },
        };
        try_run_dynamic_solver_with_config_parts(
            self,
            &[provider],
            descriptor,
            |s, _| s.workers.len(),
            runtime,
            config,
            |_| {},
            provenance,
            model,
        )?;
        Ok(())
    }
}

#[test]
fn required_assignment_order_follows_solver_not_local_search_policy() {
    static MANAGER: SolverManager<Tasks> = SolverManager::new();
    for (policy, ordering, reason, first) in [
        (
            Some(SearchPolicy::Adaptive),
            "live_support",
            "solver_request",
            [None, Some(2)],
        ),
        (
            Some(SearchPolicy::Static),
            "static",
            "solver_request",
            [Some(0), None],
        ),
        (None, "static", "phase_only", [Some(0), None]),
    ] {
        for steps in [1, 2] {
            let (id, mut events) = MANAGER
                .solve(Tasks {
                    workers: [None; 2],
                    first: [None; 2],
                    score: None,
                    policy,
                    steps,
                })
                .unwrap();
            if steps == 1 {
                loop {
                    match events.blocking_recv().unwrap() {
                        SolverEvent::Failed { error, .. } => {
                            assert!(
                                error.contains("mandatory planning work incomplete"),
                                "{error}"
                            );
                            break;
                        }
                        SolverEvent::BestSolution { .. } | SolverEvent::Completed { .. } => {
                            panic!("published an incomplete assignment")
                        }
                        SolverEvent::Cancelled { .. } => panic!("cancelled"),
                        _ => {}
                    }
                }
                MANAGER.delete(id).unwrap();
                continue;
            }
            let (solution, metadata) = loop {
                match events.blocking_recv().unwrap() {
                    SolverEvent::Completed { solution, metadata } => break (solution, metadata),
                    SolverEvent::Failed { error, .. } => panic!("{error}"),
                    SolverEvent::Cancelled { .. } => panic!("cancelled"),
                    _ => {}
                }
            };
            MANAGER.delete(id).unwrap();
            let plan = metadata.telemetry.resolved_phase_plan.unwrap();
            let construction = &plan.children[0].children[0];
            let step = if policy.is_some() {
                construction
                    .children
                    .iter()
                    .flat_map(|stage| &stage.children)
                    .find(|step| attribute(step, "kind") == Some("assignment_required"))
                    .unwrap()
            } else {
                assert_eq!(
                    construction.kind,
                    "solverforge.runtime.construction.grouped_scalar"
                );
                construction
            };
            assert_eq!(attribute(step, "construction_ordering"), Some(ordering));
            assert_eq!(
                attribute(step, "construction_ordering_reason"),
                Some(reason)
            );
            assert_eq!(solution.first, first, "{ordering}: {reason}, {steps} steps");
            assert_eq!(solution.workers, [Some(0), Some(2)]);
            assert_eq!(solution.score(), Some(DynamicScore::soft(2)));
        }
    }
}
