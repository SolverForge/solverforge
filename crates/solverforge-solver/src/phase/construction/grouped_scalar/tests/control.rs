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

#[test]
fn interrupted_required_pass_retries_the_same_rematch_at_every_poll() {
    use super::super::assignment_stream::{ResumeScratch, ScalarAssignmentMoveCursor};

    let limits = ScalarGroupLimits::new();
    let binding = assignment_binding_with_candidate_values(&descriptor(), limits, |p, row, _| {
        if row == 1 && p.assignments[0].is_some() {
            &p.candidates[row][..1]
        } else {
            &p.candidates[row]
        }
    });
    for adaptive in [false, true] {
        let mut options = ScalarAssignmentMoveOptions::for_construction(limits);
        options.rank_support = adaptive;
        let run = |cut: usize| {
            let mut input = AssignmentPlan {
                score: None,
                assignments: vec![None, None],
                candidates: vec![vec![0, 1], vec![0, 1]],
                pinned_assignment: None,
            };
            let mut cursor =
                ScalarAssignmentMoveCursor::required(&binding, &input, options, Vec::new());
            let first = cursor
                .next_move_with_control(&binding, &input, &mut || false)
                .unwrap();
            for edit in first.edits() {
                input.assignments[edit.entity_index] = edit.to_value;
            }
            assert_eq!(input.assignments, [Some(0), None]);
            assert!(cursor.resume_after_placement(
                &binding,
                &input,
                &[0],
                0,
                &mut ResumeScratch::default()
            ));
            let mut polls = 0;
            let result = cursor.next_move_with_control(&binding, &input, &mut || {
                polls += 1;
                polls >= cut
            });
            assert_eq!(result.is_none(), polls >= cut, "cut {cut}");
            let rematch = result
                .or_else(|| cursor.next_move_with_control(&binding, &input, &mut || false))
                .unwrap();
            assert_eq!(rematch.edits().len(), 2);
            for edit in rematch.edits() {
                input.assignments[edit.entity_index] = edit.to_value;
            }
            assert_eq!(input.assignments, [Some(1), Some(0)], "cut {cut}");
            polls
        };
        let polls = run(usize::MAX);
        for cut in 1..=polls {
            run(cut);
        }
    }
}
