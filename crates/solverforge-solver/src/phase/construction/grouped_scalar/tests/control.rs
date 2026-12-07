use super::*;

#[test]
fn augmenting_assignment_observes_control_during_recursive_search() {
    let descriptor = descriptor();
    let limits = ScalarGroupLimits {
        max_augmenting_depth: Some(4),
        max_rematch_size: Some(8),
        ..ScalarGroupLimits::new()
    };
    let assignment = assignment_binding(&descriptor, limits);
    let solution = AssignmentPlan {
        score: None,
        assignments: vec![Some(0), Some(1), None],
        candidates: vec![vec![0, 2], vec![1, 2], vec![0, 1]],
        pinned_assignment: None,
    };
    let mut state = ScalarAssignmentState::new(&assignment, &solution);
    let mut polls = 0;
    let candidate = assignment_move_for_entity_value(
        &assignment,
        &solution,
        &mut state,
        AssignmentRequest::root(2, 0, limits.max_augmenting_depth.unwrap_or(3)),
        ScalarAssignmentMoveOptions::for_construction(limits),
        AssignmentMoveIntent::required(),
        &mut Vec::new(),
        &mut || {
            polls += 1;
            polls >= 5
        },
    );

    assert!(candidate.is_none());
    assert!(polls >= 5, "control must be polled inside recursion");
    assert_eq!(state.current_value(0), Some(0));
    assert_eq!(state.current_value(1), Some(1));
    assert_eq!(state.current_value(2), None);
}

#[test]
fn required_value_degrees_bounds_control_polling_for_dense_rows() {
    let descriptor = descriptor();
    let limits = ScalarGroupLimits::new();
    let assignment = assignment_binding(&descriptor, limits);
    let candidate_count = GENERATION_POLL_INTERVAL * 2;
    let solution = AssignmentPlan {
        score: None,
        assignments: vec![None],
        candidates: vec![(0..candidate_count).collect()],
        pinned_assignment: None,
    };
    let mut polls = 0;

    let degrees = required_value_degrees(&assignment, &solution, &[0], None, &mut || {
        polls += 1;
        false
    })
    .expect("uninterrupted degree preprocessing must complete");

    assert_eq!(degrees.len(), candidate_count);
    assert_eq!(polls, 4, "poll once per row, interval, and final boundary");
}
