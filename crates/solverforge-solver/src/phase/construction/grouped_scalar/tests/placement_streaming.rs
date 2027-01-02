//! T08 pins: candidate-backed placement streaming. The placement cursor
//! retains its prevalidated seed store, so repeated placement pulls never
//! re-enumerate the candidate provider, and completed placements are skipped
//! without rebuilding.

use super::*;

use crate::builder::ScalarGroupBinding;
use crate::descriptor::collect_bindings;
use crate::descriptor::ResolvedVariableBinding;
use crate::phase::construction::{EntityPlacer, EntityPlacerCursor};
use std::sync::atomic::{AtomicUsize, Ordering};

static PROVIDER_CALLS: AtomicUsize = AtomicUsize::new(0);

fn counting_provider(
    _solution: &AssignmentPlan,
    _limits: ScalarGroupLimits,
) -> Vec<crate::planning::ScalarCandidate<AssignmentPlan>> {
    PROVIDER_CALLS.fetch_add(1, Ordering::SeqCst);
    let target = crate::planning::scalar::target::ScalarTarget::from_descriptor_index(0, "worker");
    (0..4)
        .map(|entity| {
            crate::planning::ScalarCandidate::new("batch", vec![target.set(entity, Some(entity))])
        })
        .collect()
}

fn candidate_group() -> ScalarGroupBinding<AssignmentPlan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Task",
        entity_count,
        "worker",
        current_value,
        set_value,
        ValueSource::CountableRange { from: 0, to: 4 },
        true,
    );
    ScalarGroupBinding::bind(
        crate::planning::ScalarGroup::candidates(
            "static_group",
            vec![crate::planning::scalar::target::ScalarTarget::from_descriptor_index(0, "worker")],
            counting_provider,
        ),
        &[slot],
    )
}

#[test]
fn candidate_kind_placements_stream_from_a_retained_provider_scan() {
    use crate::heuristic::selector::move_selector::MoveCursor;

    let descriptor = descriptor();
    let group = candidate_group();
    let bindings: Vec<_> = collect_bindings(&descriptor)
        .into_iter()
        .map(ResolvedVariableBinding::new)
        .collect();
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None; 4],
        candidates: vec![vec![]; 4],
        pinned_assignment: None,
    };
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.assignments.len());
    let placer = super::super::placer::ScalarGroupPlacer::new(
        0,
        &group,
        &bindings,
        ScalarGroupLimits::new(),
        ConstructionHeuristicType::FirstFit,
        ConstructionObligation::AssignWhenCandidateExists,
        false,
    );
    for (stop_at, calls) in [(1, 0), (2, 1), (4, 1)] {
        PROVIDER_CALLS.store(0, Ordering::SeqCst);
        let mut interrupted = placer.open_cursor(&director);
        let mut polls = 0;
        assert!(interrupted
            .next_placement(
                &director,
                |_| panic!("partial batch"),
                || {
                    polls += 1;
                    polls >= stop_at
                }
            )
            .is_none());
        assert_eq!(PROVIDER_CALLS.load(Ordering::SeqCst), calls);
        // An interrupted batch must restart once, then stream to exhaustion.
        for row in 0..4 {
            let placement = interrupted
                .next_placement(&director, |_| false, || false)
                .unwrap();
            assert_eq!(
                placement.construction_target().scalar_slots(),
                [bindings[0].slot_id(row)]
            );
        }
        assert!(interrupted
            .next_placement(&director, |_| false, || false)
            .is_none());
        assert_eq!(PROVIDER_CALLS.load(Ordering::SeqCst), calls + 1);
    }
    PROVIDER_CALLS.store(0, Ordering::SeqCst);
    let mut cursor = placer.open_cursor(&director);
    let mut placements = 0usize;
    while let Some(mut placement) = cursor.next_placement(&director, |_| false, || false) {
        assert!(
            placement
                .candidates_mut()
                .next_candidate(director.working_solution())
                .is_some(),
            "each streamed placement must expose at least one prevalidated candidate"
        );
        assert!(!bindings.is_empty());
        assert!(std::ptr::eq(placer.bindings(), bindings.as_slice()));
        placement.candidates_mut().assert_borrows(&group);
        placements += 1;
    }
    assert_eq!(placements, 4);
    assert_eq!(
        PROVIDER_CALLS.load(Ordering::SeqCst),
        1,
        "the provider must be scanned once, not once per placement pull"
    );
}

#[test]
fn candidate_placements_own_one_slot_list_and_preserve_explicit_keys_and_order() {
    use crate::heuristic::selector::move_selector::MoveCursor;
    use crate::phase::construction::ConstructionGroupSlotId;
    use crate::planning::ScalarCandidate;

    let mut group = candidate_group();
    let ScalarGroupBindingKind::Candidates {
        candidate_provider, ..
    } = &mut group.kind
    else {
        panic!()
    };
    *candidate_provider = |_, _| {
        let target = ScalarTarget::from_descriptor_index(0, "worker");
        let pair = |a, b, order, value| {
            ScalarCandidate::new("pair", vec![target.set(a, Some(0)), target.set(b, Some(1))])
                .with_construction_entity_order_key(order)
                .with_construction_value_order_key(value)
        };
        vec![
            pair(3, 1, 2, 7),
            pair(0, 2, 3, 5).with_construction_slot_key(41),
            pair(1, 3, 2, 4),
            pair(3, 1, 2, 3).with_construction_slot_key(41),
            pair(3, 1, 2, 1).with_construction_slot_key(42),
        ]
    };
    let descriptor = descriptor();
    let bindings: Vec<_> = collect_bindings(&descriptor)
        .into_iter()
        .map(ResolvedVariableBinding::new)
        .collect();
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None; 4],
        candidates: vec![vec![]; 4],
        pinned_assignment: None,
    };
    let director = ScoreDirector::simple(plan, descriptor, |plan, _| plan.assignments.len());
    let placer = super::super::placer::ScalarGroupPlacer::new(
        9,
        &group,
        &bindings,
        ScalarGroupLimits::new(),
        ConstructionHeuristicType::FirstFitDecreasing,
        ConstructionObligation::AssignWhenCandidateExists,
        false,
    );
    let mut cursor = placer.open_cursor(&director);
    for (key, rows, values) in [
        (Some(41), [0, 2], &[5][..]),
        (None, [1, 3], &[7, 4][..]),
        (Some(41), [1, 3], &[3][..]),
        (Some(42), [1, 3], &[1][..]),
    ] {
        let mut storage = std::ptr::null();
        let mut placement = cursor
            .next_placement(
                &director,
                |probe| {
                    storage = probe.construction_target().scalar_slots().as_ptr();
                    false
                },
                || false,
            )
            .unwrap();
        let target = placement.construction_target();
        let expected = key.map(|k| ConstructionGroupSlotId::new(9, k));
        assert_eq!(target.group_slot(), expected.as_ref());
        assert_eq!(
            target.scalar_slots(),
            rows.map(|row| bindings[0].slot_id(row))
        );
        assert_eq!(target.scalar_slots().as_ptr(), storage);
        let solution = director.working_solution();
        for &value in values {
            let id = placement.candidates_mut().next_candidate(solution).unwrap();
            assert!(std::ptr::eq(
                placement.construction_target_for_move(id),
                placement.construction_target()
            ));
            let mov = placement.candidates_mut().take_candidate(id);
            assert_eq!(mov.construction_value_order_key(), Some(value));
        }
        assert!(placement
            .candidates_mut()
            .next_candidate(solution)
            .is_none());
    }
    assert!(cursor
        .next_placement(&director, |_| false, || false)
        .is_none());
}

#[test]
fn cancelled_group_scan_never_exposes_a_partial_batch() {
    use crate::builder::selector::GroupedScalarSelector;
    use crate::heuristic::selector::move_selector::MoveCursor;

    struct Control(usize);
    impl crate::stats::choice::Observe for Control {
        fn stopped(&mut self) -> bool {
            self.0 = self.0.saturating_sub(1);
            self.0 == 0
        }
    }
    let mut group = candidate_group();
    let ScalarGroupBindingKind::Candidates {
        candidate_provider, ..
    } = &mut group.kind
    else {
        panic!()
    };
    *candidate_provider = |_, _| {
        let target = ScalarTarget::from_descriptor_index(0, "worker");
        (0..4)
            .map(|i| crate::planning::ScalarCandidate::new("batch", vec![target.set(i, Some(i))]))
            .collect()
    };
    let groups = std::slice::from_ref(&group);
    let selector = GroupedScalarSelector::new(0, None, None, false);
    let plan = AssignmentPlan {
        score: None,
        assignments: vec![None; 4],
        candidates: vec![vec![]; 4],
        pinned_assignment: None,
    };
    let director = ScoreDirector::simple(plan, descriptor(), |plan, _| plan.assignments.len());
    let solution = director.working_solution();
    for stop in 2..=5 {
        let mut cursor = selector.open_group(groups, &mut None, &director, Default::default());
        assert!(cursor
            .pull_group(
                solution,
                &mut || false,
                &mut Control(stop),
                |_, _, _| 0,
                |_, _| 0
            )
            .is_none());
        assert!(cursor.next_candidate(solution).is_none());
    }
    let mut fresh = selector.open_group(groups, &mut None, &director, Default::default());
    assert_eq!(
        std::iter::from_fn(|| fresh.next_candidate(solution)).count(),
        4
    );
}

#[test]
fn grouped_trial_undo_and_winner_borrow_the_dynamic_member_slot() {
    use crate::builder::context::scalar::group::ScalarGroupMemberBinding;
    use crate::builder::selector::GroupedScalarSelector;
    use crate::heuristic::r#move::Move;
    use crate::heuristic::selector::move_selector::{MoveCandidateRef, MoveCursor};
    use crate::heuristic::selector::scalar_neighborhood::tests::{scalar_director, slot};

    let mut member = ScalarGroupMemberBinding::from_dynamic_slot(slot());
    member.canonicalize_dynamic_slot(slot()).unwrap();
    let group = ScalarGroupBinding {
        group_name: "dynamic",
        limits: ScalarGroupLimits::new(),
        kind: ScalarGroupBindingKind::Candidates {
            members: vec![member],
            candidate_provider: |_, _| {
                let target = ScalarTarget::from_descriptor_index(0, "value");
                vec![crate::planning::ScalarCandidate::new(
                    "swap",
                    vec![target.set(0, Some(1)), target.set(1, Some(0))],
                )]
            },
        },
    };
    let original = std::ptr::from_ref(group.members()[0].dynamic_slot());
    let groups = std::slice::from_ref(&group);
    let selector = GroupedScalarSelector::new(0, None, None, false);
    let mut director = scalar_director(vec![Some(0), Some(1)], vec![0, 1]);
    let winner = {
        let mut cursor = selector.open_group(groups, &mut None, &director, Default::default());
        let id = cursor.next_candidate(director.working_solution()).unwrap();
        let MoveCandidateRef::Borrowed(trial) = cursor.candidate(id).unwrap() else {
            panic!("expected a grouped move");
        };
        assert_eq!(trial.edits().len(), 2);
        for edit in trial.edits() {
            assert!(std::ptr::eq(original, edit.dynamic_slot()));
        }
        let values = |director: &ScoreDirector<_, ()>| {
            [0, 1].map(|row| {
                trial.edits()[row]
                    .dynamic_slot()
                    .current_value(director.working_solution(), row)
            })
        };
        let undo = trial.do_move(&mut director);
        assert_eq!(values(&director), [Some(1), Some(0)]);
        trial.undo_move(&mut director, undo);
        assert_eq!(values(&director), [Some(0), Some(1)]);
        cursor.take_candidate(id)
    };
    winner.do_move(&mut director);
    for edit in winner.edits() {
        assert!(std::ptr::eq(original, edit.dynamic_slot()));
        assert_eq!(
            edit.dynamic_slot()
                .current_value(director.working_solution(), edit.entity_index),
            edit.to_value
        );
    }
}
