use super::*;

#[test]
fn crowded_recursive_capacity_scan_stops_before_reading_the_next_bucket_chunk() {
    thread_local! { static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    let declaration = ScalarGroup::assignment(
        "worker_assignment",
        ScalarTarget::from_descriptor_index(0, "worker"),
    )
    .with_required_entity(required)
    .with_capacity_key(|_, _, value| {
        READS.set(READS.get() + 1);
        Some(value)
    });
    let ScalarGroupBindingKind::Assignment(group) =
        bind_test_assignment(&descriptor(), candidates, declaration).kind
    else {
        panic!()
    };
    let count = 3 * GENERATION_POLL_INTERVAL;
    let mut plan = AssignmentPlan {
        score: None,
        assignments: vec![Some(0); count + 1],
        candidates: vec![vec![0]; count + 1],
        pinned_assignment: None,
    };
    plan.assignments[count] = None;
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    for cancel in [true, false] {
        READS.set(0);
        assert!(assignment_move_for_entity_value(
            &group,
            &plan,
            &mut state,
            AssignmentRequest::root(count, 0, 1),
            ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new()),
            AssignmentMoveIntent::required(),
            &mut Vec::new(),
            &mut || cancel && READS.get() > 0
        )
        .is_none());
        if cancel {
            assert_eq!(READS.get(), GENERATION_POLL_INTERVAL);
        } else {
            assert!(READS.get() > count);
        }
        assert_eq!(state.index_snapshot(), before);
    }
}
