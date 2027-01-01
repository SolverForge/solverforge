use super::*;

#[test]
fn selector_candidate_dimensions_share_one_rotation_without_cloning() {
    #[derive(Debug, Eq, PartialEq)]
    struct NonCloneCandidate(u8);

    let context = MoveStreamContext::new(17, 23, None).with_selection_order(SelectionOrder::Random);
    let entity_offset = context
        .offset_seed(0xC0A1_E5CE_AAA0_0002)
        .wrapping_add(context.step_index() as usize);
    let options = ScalarAssignmentMoveOptions::for_selector(
        ScalarGroupLimits::new(),
        None,
        256,
        entity_offset,
    );
    let mut short = (0..5).map(NonCloneCandidate).collect::<Vec<_>>();
    let mut long = (0..8).map(NonCloneCandidate).collect::<Vec<_>>();
    let mut expected_short = (0..5).map(NonCloneCandidate).collect::<Vec<_>>();
    let mut expected_long = (0..8).map(NonCloneCandidate).collect::<Vec<_>>();
    let short_len = expected_short.len();
    let long_len = expected_long.len();
    expected_short.rotate_left(options.entity_offset % short_len);
    expected_long.rotate_left(options.entity_offset % long_len);

    order_candidates(&mut short, options);
    order_candidates(&mut long, options);

    assert_eq!(short, expected_short);
    assert_eq!(long, expected_long);
}

#[test]
fn original_selector_order_keeps_assignment_candidates_canonical() {
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 256, 0);
    let mut candidates = vec![0, 1, 2, 3];

    order_candidates(&mut candidates, options);

    assert_eq!(candidates, [0, 1, 2, 3]);
}

#[test]
fn numeric_order_sorts_only_the_requested_prefix_and_preserves_duplicates() {
    let group = assignment_binding(&descriptor(), ScalarGroupLimits::new());
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None],
        candidates: vec![vec![usize::MAX, 4, 1, 4, 0]],
        pinned_assignment: None,
    };
    let mut values = vec![9];
    let all = &[0, 1, 4, 4, usize::MAX][..];
    for (limit, expected) in [
        (None, all),
        (Some(4), &all[1..]),
        (Some(0), &[]),
        (Some(1), &all[4..]),
        (Some(usize::MAX), all),
    ] {
        group.candidate_values_into(&plan, 0, limit, &mut values);
        assert_eq!(values, expected);
        assert!(group
            .path_alternatives(&plan, 0, limit, || false)
            .unwrap()
            .eq(expected.iter().copied()));
    }
}

#[test]
fn path_ranking_stops_before_reading_the_next_chunk_and_retries_in_order() {
    use crate::phase::control::GENERATION_POLL_INTERVAL as N;
    thread_local! { static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    let declaration = ScalarGroup::assignment(
        "worker_assignment",
        ScalarTarget::from_descriptor_index(0, "worker"),
    )
    .with_value_order(|_, _, value| {
        CALLS.set(CALLS.get() + 1);
        (value % 7) as i64
    });
    let binding = bind_test_assignment(&descriptor(), candidates, declaration);
    let ScalarGroupBindingKind::Assignment(group) = binding.kind else {
        panic!()
    };
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None],
        candidates: vec![(0..3 * N).rev().map(|i| i / 2).collect()],
        pinned_assignment: None,
    };
    let limit = Some(2 * N + 1);
    assert!(group.path_alternatives(&plan, 0, limit, || true).is_none());
    assert_eq!(CALLS.get(), N);
    CALLS.set(0);
    let retry = group.path_alternatives(&plan, 0, limit, || false).unwrap();
    assert_eq!(CALLS.get(), 2 * N + 1);
    let mut values = vec![usize::MAX];
    let mut polls = 0;
    assert!(group
        .candidate_values_observed(&plan, 0, limit, &mut values, || {
            polls += 1;
            polls == 3
        })
        .is_none());
    assert!(values.is_empty());
    group
        .candidate_values_observed(&plan, 0, limit, &mut values, || false)
        .unwrap();
    assert!(retry.eq(values));
}

#[test]
fn degree_counts_skip_order_hooks_and_rank_ties_keep_binding_order() {
    use super::super::assignment_entity::{AssignmentMoveKind, EntityValueCursor};
    use super::super::assignment_family::AssignmentPass;

    thread_local! {
        static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let declaration = ScalarGroup::assignment(
        "worker_assignment",
        ScalarTarget::from_descriptor_index(0, "worker"),
    )
    .with_required_entity(required)
    .with_capacity_key(capacity_key)
    .with_value_order(|_, _, value| {
        CALLS.set(CALLS.get() + 1);
        i64::from(value != 3)
    });
    let binding = bind_test_assignment(&descriptor(), candidates, declaration);
    let ScalarGroupBindingKind::Assignment(group) = binding.kind else {
        panic!("expected assignment metadata");
    };
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None, None],
        candidates: vec![vec![2, 1, 3, 1, 0], vec![4]],
        pinned_assignment: None,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    options.value_candidate_limit = Some(4);
    let mut ordered = Vec::new();
    CALLS.set(0);
    group.candidate_values_into(&plan, 0, Some(4), &mut ordered);
    assert_eq!(ordered, [3, 1, 1, 2]);
    let binding_calls = CALLS.replace(0);
    assert!(binding_calls > 0);
    for scarcity in [true, false] {
        options.required_scarcity_ordering = scarcity;
        let degrees =
            required_value_degrees(&group, &plan, &[0, 1], Some(4), &mut || false).unwrap();
        assert_eq!(CALLS.get(), 0);
        assert_eq!(degrees.len(), 4);
        assert_eq!(degrees[&1], 2);
        let mut cursor = EntityValueCursor {
            entities: vec![0, 1],
            entity_pos: 0,
            values: Vec::new(),
            value_pos: 0,
            value_degrees: degrees,
            options,
            kind: AssignmentMoveKind::Required,
            pass: AssignmentPass::Augmenting,
        };
        cursor
            .next(&group, &plan, &mut state, &mut Vec::new(), &mut || false)
            .expect("a free value");
        assert_eq!(cursor.values, [3, 2, 1, 1]);
        assert_eq!(CALLS.replace(0), binding_calls);
        cursor.invalidate_augmenting_degrees();
        assert_eq!(CALLS.get(), 0);
        assert!(cursor.value_degrees.is_empty());
    }
}
