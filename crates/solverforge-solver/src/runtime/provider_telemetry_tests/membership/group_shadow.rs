//! A grouped commit can rekey an untouched row in its own assignment pool.
use super::*;
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

#[derive(Clone, Debug)]
struct Roster {
    workers: Vec<Option<usize>>,
    reserved: usize,
    score: Option<HardSoftScore>,
}

impl PlanningSolution for Roster {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }

    fn update_all_shadows(&mut self) {
        self.reserved = if self.workers[0] == Some(1) { 5 } else { 4 };
    }

    fn update_entity_shadows(&mut self, _: usize, row: usize) {
        if row == 0 {
            self.update_all_shadows();
        }
    }
}

fn roster_descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Roster", TypeId::of::<Roster>()).with_entity(
        EntityDescriptor::new("Shift", TypeId::of::<Option<usize>>(), "workers")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Shift",
                "workers",
                |p: &Roster| &p.workers,
                |p: &mut Roster| &mut p.workers,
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

fn candidates(_: &Roster, row: usize, _: usize) -> &'static [usize] {
    match row {
        0 => &[0, 1],
        1 => &[2],
        2 => &[3, 4],
        _ => unreachable!(),
    }
}

fn solve(
    first: usize,
    steps: u64,
    threads: MoveThreadCount,
) -> (Vec<Option<usize>>, HardSoftScore) {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Shift",
        |p: &Roster| p.workers.len(),
        "worker",
        |p, row, _| p.workers[row],
        |p, row, _, value| p.workers[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: candidates,
        },
        true,
    )
    .with_candidate_values(candidates);
    // Row 1 always has worker 2. Only its reservation changes, freeing 4 for row 2.
    let group = ScalarGroup::assignment(
        "assignment",
        ScalarTarget::from_descriptor_index(0, "worker"),
    )
    .with_required_entity(|_: &Roster, _| true)
    .with_capacity_key(|p, row, value| Some(if row == 1 { p.reserved } else { value }));
    let groups = bind_scalar_groups(vec![group], &[slot]);
    let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);
    let context: SearchContext<Roster, usize, Meter, Meter> =
        SearchContext::new(roster_descriptor(), model, Some(7)).unwrap();
    let mut cfg = config();
    cfg.search_policy = Some(SearchPolicy::Adaptive);
    cfg.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.termination.as_mut().unwrap().step_count_limit = Some(steps);
    phase.move_selector = Some(MoveSelectorConfig::GroupedScalarMoveSelector(
        GroupedScalarMoveSelectorConfig {
            selection_order: Some(SelectionOrder::Random),
            selection_metric: None,
            group_name: "assignment".into(),
            value_candidate_limit: None,
            max_moves_per_step: None,
            require_hard_improvement: false,
        },
    ));
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let constraints = |_: &Roster| {
        (IncrementalUniConstraint::new(
            ConstraintRef::new("", "prefer workers 1 and 4"),
            ImpactType::Penalty,
            source(
                (|p: &Roster| p.workers.as_slice()) as fn(&Roster) -> &[Option<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &Roster, worker: &Option<usize>| matches!(worker, Some(0 | 3)),
            |worker: &Option<usize>| HardSoftScore::of(if *worker == Some(3) { 2 } else { 1 }, 0),
            false,
        ),)
    };
    let plan = Roster {
        workers: vec![Some(first), Some(2), Some(3)],
        reserved: usize::MAX,
        score: None,
    };
    let descriptor = roster_descriptor();
    let initial = constraints(&plan);
    let director = ScoreDirector::with_replicas(plan, initial, constraints, &descriptor, |p, _| {
        p.workers.len()
    });
    let mut scope = SolverScope::new(director).with_seed(7);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(scope.stats().moves_applied(), steps);
    assert_eq!(scope.working_solution().reserved, 5);
    (
        scope.working_solution().workers.clone(),
        scope.calculate_score(),
    )
}

#[test]
fn compiled_group_commit_rekeys_unchanged_peer_before_next_choice() {
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        // The larger gain is blocked until the first commit moves the reservation.
        let prefix = solve(0, 1, threads.clone());
        assert_eq!(prefix.0, [Some(1), Some(2), Some(3)]);
        assert_eq!(prefix.1, HardSoftScore::of(-2, 0));
        let rebuilt = solve(1, 1, threads.clone());
        assert_eq!(rebuilt.0, [Some(1), Some(2), Some(4)]);
        assert_eq!(rebuilt.1, HardSoftScore::of(0, 0));
        assert_eq!(solve(0, 2, threads), rebuilt);
    }
}
