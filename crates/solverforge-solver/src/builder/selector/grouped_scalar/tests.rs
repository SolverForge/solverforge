//! A retained assignment pool is matched by working-solution generation only,
//! and every solver scope counts generations from zero. That is sound because
//! a configured solve compiles its own runner and consumes it, so no pool can
//! meet a second scope.

use std::any::TypeId;

use solverforge_config::{
    AcceptorConfig, ForagerConfig, GroupedScalarMoveSelectorConfig, LocalSearchConfig,
    MoveSelectorConfig, PhaseConfig, SearchPolicy, SelectionOrder, SolverConfig, TerminationConfig,
};
use solverforge_core::domain::{
    EntityClassId, EntityCollectionExtractor, EntityDescriptor, PlanningSolution,
    SolutionDescriptor, ValueRangeType, VariableDescriptor, VariableId,
};
use solverforge_core::score::SoftScore;
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::IncrementalUniConstraint;

use crate::{
    bind_scalar_groups, try_run_solver_with_config_and_search, DefaultCrossEntityDistanceMeter,
    RuntimeModel, ScalarGroup, ScalarTarget, ScalarVariableSlot, SearchContext, SolverRuntime,
    ValueSource, VariableSlot,
};

type Meter = DefaultCrossEntityDistanceMeter;

#[derive(Clone, Debug)]
struct Crew {
    workers: Vec<Option<usize>>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Crew {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Crew", TypeId::of::<Crew>()).with_entity(
        EntityDescriptor::new("Task", TypeId::of::<Option<usize>>(), "workers")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Task",
                "workers",
                |plan: &Crew| &plan.workers,
                |plan: &mut Crew| &mut plan.workers,
            )))
            .with_variable(
                VariableDescriptor::genuine("worker")
                    .with_logical_id(VariableId(0))
                    .with_allows_unassigned(true)
                    .with_value_range_type(ValueRangeType::EntityDependent)
                    .with_usize_accessors(
                        |task| *task.downcast_ref::<Option<usize>>().unwrap(),
                        |task, value| *task.downcast_mut::<Option<usize>>().unwrap() = value,
                    ),
            ),
    )
}

fn candidates(_: &Crew, _: usize, _: usize) -> &'static [usize] {
    &[0, 1]
}

fn one_step_config() -> SolverConfig {
    SolverConfig {
        random_seed: Some(7),
        search_policy: Some(SearchPolicy::Adaptive),
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            acceptor: Some(AcceptorConfig::HillClimbing {}),
            forager: Some(ForagerConfig::BestScore {}),
            move_selector: Some(MoveSelectorConfig::GroupedScalarMoveSelector(
                GroupedScalarMoveSelectorConfig {
                    selection_order: Some(SelectionOrder::Random),
                    selection_metric: None,
                    group_name: "tasks".into(),
                    value_candidate_limit: None,
                    max_moves_per_step: None,
                    require_hard_improvement: false,
                },
            )),
            termination: Some(TerminationConfig {
                step_count_limit: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        })],
        ..Default::default()
    }
}

/// Runs one public configured solve with a single step. Every task not held
/// by worker 0 costs one point.
fn solve(workers: [Option<usize>; 2]) -> Vec<Option<usize>> {
    let constraints = |_: &Crew| {
        (IncrementalUniConstraint::new(
            ConstraintRef::new("", "prefer worker 0"),
            ImpactType::Penalty,
            source(
                (|plan: &Crew| plan.workers.as_slice()) as fn(&Crew) -> &[Option<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &Crew, worker: &Option<usize>| *worker != Some(0),
            |_: &Option<usize>| SoftScore::of(1),
            false,
        ),)
    };
    try_run_solver_with_config_and_search(
        Crew {
            workers: workers.into(),
            score: None,
        },
        constraints,
        descriptor(),
        |plan: &Crew, _| plan.workers.len(),
        SolverRuntime::detached(),
        one_step_config(),
        |_: &Crew| {},
        None,
        |config, descriptor| {
            let slot = ScalarVariableSlot::new(
                0,
                0,
                "Task",
                |plan: &Crew| plan.workers.len(),
                "worker",
                |plan: &Crew, row, _| plan.workers[row],
                |plan: &mut Crew, row, _, value| plan.workers[row] = value,
                ValueSource::EntitySlice {
                    values_for_entity: candidates,
                },
                true,
            )
            .with_candidate_values(candidates);
            let group =
                ScalarGroup::assignment("tasks", ScalarTarget::from_descriptor_index(0, "worker"));
            let groups = bind_scalar_groups(vec![group], &[slot]);
            let model =
                RuntimeModel::<Crew, usize, Meter, Meter>::new(vec![VariableSlot::Scalar(slot)])
                    .with_scalar_groups(groups);
            Ok(SearchContext::new(descriptor, model, config.resolved_random_seed())?.defaults())
        },
    )
    .expect("the grouped solve must complete")
    .workers
}

#[test]
fn repeated_configured_solves_never_share_a_retained_assignment_pool() {
    // The first solve is already optimal, so its only step opens the pool at
    // generation zero and commits nothing. The next solve has the same row
    // count and also opens at generation zero. With the first solve's pool its
    // moved row would still read as worker 0 and the repair would be skipped.
    assert_eq!(solve([Some(0), Some(0)]), [Some(0), Some(0)]);
    assert_eq!(solve([Some(0), Some(1)]), [Some(0), Some(0)]);
    assert_eq!(solve([Some(1), Some(0)]), [Some(0), Some(0)]);
}
