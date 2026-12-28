use super::*;
use solverforge_scoring::Director;

struct OptionalDirector {
    plan: AssignmentPlan,
    descriptor: SolutionDescriptor,
}

impl Director<AssignmentPlan> for OptionalDirector {
    fn working_solution(&self) -> &AssignmentPlan {
        &self.plan
    }
    fn working_solution_mut(&mut self) -> &mut AssignmentPlan {
        &mut self.plan
    }
    fn calculate_score(&mut self) -> SoftScore {
        let score = SoftScore::of(
            (if self.plan.assignments[0].is_some() {
                -10
            } else {
                0
            }) + (if self.plan.assignments[1].is_some() {
                1
            } else {
                0
            }),
        );
        self.plan.set_score(Some(score));
        score
    }
    fn solution_descriptor(&self) -> &SolutionDescriptor {
        &self.descriptor
    }
    fn clone_working_solution(&self) -> AssignmentPlan {
        self.plan.clone()
    }
    fn before_variable_changed(&mut self, _: usize, _: usize) {}
    fn after_variable_changed(&mut self, _: usize, _: usize) {}
    fn entity_count(&self, index: usize) -> Option<usize> {
        (index == 0).then_some(self.plan.assignments.len())
    }
    fn total_entity_count(&self) -> Option<usize> {
        Some(self.plan.assignments.len())
    }
    fn constraint_metadata(&self) -> Vec<solverforge_scoring::ConstraintMetadata<'_>> {
        Vec::new()
    }
}

fn optional_group(
    descriptor: &SolutionDescriptor,
    limits: ScalarGroupLimits,
    candidate_values: TestCandidateValues,
) -> ScalarGroupBinding<AssignmentPlan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Task",
        entity_count,
        "worker",
        current_value,
        set_value,
        ValueSource::EntitySlice {
            values_for_entity: candidate_values,
        },
        true,
    )
    .with_candidate_values(candidate_values);
    let groups = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "worker_assignment",
            ScalarTarget::from_descriptor_index(0, "worker"),
        )
        .with_capacity_key(capacity_key)
        .with_limits(limits)],
        &[slot],
    );
    RuntimeModel::<
        AssignmentPlan,
        usize,
        DefaultCrossEntityDistanceMeter,
        DefaultCrossEntityDistanceMeter,
    >::new(vec![VariableSlot::Scalar(slot)])
    .with_scalar_groups(groups)
    .resolve_dynamic_descriptor_indexes(descriptor)
    .expect("optional model must resolve")
    .scalar_groups()[0]
        .clone()
}

#[test]
fn completed_optional_row_does_not_starve_later_row_at_candidate_limit() {
    assert_later_optional_row_reached(Some(2));
}

#[test]
fn completed_optional_row_does_not_end_uncapped_construction() {
    assert_later_optional_row_reached(None);
}

fn assert_later_optional_row_reached(group_candidate_limit: Option<usize>) {
    let descriptor = descriptor();
    let group = optional_group(&descriptor, ScalarGroupLimits::new(), candidates);
    let bindings = collect_bindings(&descriptor)
        .into_iter()
        .map(ResolvedVariableBinding::new)
        .collect();
    let input = AssignmentPlan {
        score: None,
        assignments: vec![None, None],
        candidates: vec![vec![0, 1], vec![2, 3]],
        pinned_assignment: None,
    };
    let director = OptionalDirector {
        plan: input,
        descriptor,
    };
    let mut scope = SolverScope::new(director);
    let config = ConstructionHeuristicConfig {
        construction_heuristic_type: ConstructionHeuristicType::CheapestInsertion,
        construction_obligation: ConstructionObligation::PreserveUnassigned,
        group_candidate_limit,
        ..ConstructionHeuristicConfig::default()
    };
    let mut phase =
        build_scalar_group_construction(Some(&config), 0, group, bindings, false, false);

    phase.solve(&mut scope);

    assert_eq!(
        scope.working_solution().assignments,
        vec![None, Some(2)],
        "keeping an earlier optional row must not exhaust the next placement's candidate budget"
    );
}

static COMPLETED_ROW_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn tracked_optional_candidates(plan: &AssignmentPlan, entity: usize, _: usize) -> &[usize] {
    if entity < plan.assignments.len() - 1 {
        COMPLETED_ROW_READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    &plan.candidates[entity]
}

#[test]
fn completion_probe_stops_on_fresh_and_recycled_placements() {
    use crate::phase::construction::{EntityPlacer, EntityPlacerCursor};
    use std::cell::Cell;
    let chunk = crate::phase::control::GENERATION_POLL_INTERVAL;
    let n = 4 * chunk;
    let descriptor = descriptor();
    let limits = ScalarGroupLimits::new();
    let group = optional_group(&descriptor, limits, candidates);
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None; n],
        candidates: (0..n).map(|row| vec![row]).collect(),
        pinned_assignment: None,
    };
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.assignments.len());
    let placer = super::super::placer::ScalarGroupPlacer::new(
        0,
        group,
        Vec::new(),
        limits,
        ConstructionHeuristicType::CheapestInsertion,
        ConstructionObligation::PreserveUnassigned,
        false,
    );
    for recycled in [false, true] {
        let mut cursor = placer.open_cursor(&director);
        let probes = Cell::new(0);
        if recycled {
            let placement = cursor
                .next_placement(
                    &director,
                    |p| {
                        probes.set(probes.get() + 1);
                        p.construction_target()
                            .scalar_slots()
                            .iter()
                            .any(|slot| slot.entity_index() < n - 1)
                    },
                    || false,
                )
                .unwrap();
            assert_eq!(
                probes.get(),
                n + 1,
                "one probe per row plus final placement"
            );
            cursor.recycle(placement);
            probes.set(0);
        }
        assert!(cursor
            .next_placement(
                &director,
                |_| {
                    probes.set(probes.get() + 1);
                    true
                },
                || probes.get() > 0
            )
            .is_none());
        assert_eq!(probes.get(), chunk, "recycled={recycled}");
        assert!(director
            .working_solution()
            .assignments
            .iter()
            .all(Option::is_none));
    }
}

#[test]
fn completed_optional_prefix_is_not_regenerated() {
    use crate::heuristic::selector::move_selector::MoveCursor;
    use crate::phase::construction::{EntityPlacer, EntityPlacerCursor};

    COMPLETED_ROW_READS.store(0, std::sync::atomic::Ordering::SeqCst);
    let descriptor = descriptor();
    let limits = ScalarGroupLimits::new();
    let group = optional_group(&descriptor, limits, tracked_optional_candidates);
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None; 64],
        candidates: (0..64)
            .map(|row| (row * 32..(row + 1) * 32).collect())
            .collect(),
        pinned_assignment: None,
    };
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.assignments.len());
    let placer = super::super::placer::ScalarGroupPlacer::new(
        0,
        group,
        Vec::new(),
        limits,
        ConstructionHeuristicType::CheapestInsertion,
        ConstructionObligation::PreserveUnassigned,
        false,
    );
    let mut cursor = placer.open_cursor(&director);
    let mut placement = cursor
        .next_placement(
            &director,
            |placement| {
                placement
                    .construction_target()
                    .scalar_slots()
                    .iter()
                    .any(|slot| slot.entity_index() < 63)
            },
            || false,
        )
        .expect("unfinished final row must be reached");
    let id = placement
        .candidates_mut()
        .next_candidate(director.working_solution())
        .expect("final row must have a candidate");
    let candidate = placement
        .candidates()
        .candidate(id)
        .expect("candidate must remain borrowable");
    let crate::heuristic::selector::move_selector::MoveCandidateRef::Borrowed(mov) = candidate
    else {
        panic!("grouped assignment must retain a borrowed candidate");
    };
    assert_eq!(mov.edits()[0].entity_index, 63);
    assert_eq!(
        COMPLETED_ROW_READS.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "completed roots must be excluded before reading domains or generating moves"
    );
}

#[test]
fn optional_path_cannot_evict_an_optional_capacity_owner() {
    let binding = super::augmenting_overlay::mixed_binding();
    // Row 0 holds the slot. The rule also conflicts with required row 2,
    // but rematching it cannot free the capacity held by row 0.
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![Some(0), None, Some(0)],
        candidates: vec![vec![0], vec![0], vec![0, 1]],
        pinned_assignment: None,
    };
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    let before = state.index_snapshot();
    let mut probes = |depth| {
        let mut polls = 0;
        let candidate = assignment_move_for_entity_value(
            &binding,
            &plan,
            &mut state,
            AssignmentRequest::root(1, 0, depth),
            ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new()),
            AssignmentMoveIntent::optional(),
            &mut Vec::new(),
            &mut || {
                polls += 1;
                false
            },
        );
        assert!(candidate.is_none());
        assert_eq!(state.index_snapshot(), before);
        polls
    };
    assert_eq!(probes(3), probes(0), "must stop before probing rematches");
}
