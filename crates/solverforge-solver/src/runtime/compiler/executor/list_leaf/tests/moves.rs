use crate::builder::context::RuntimeListElement;
use crate::heuristic::r#move::metadata::{encode_option_debug, encode_runtime_dynamic_list_source};
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::MoveCursor;

use super::super::super::super::graph::ListLeafKind;
use super::super::spec::RuntimeListRecipe;
use super::super::RuntimeListMove;
use super::clone_tracking::{
    meter_clones, reset_meter_clones, reset_solution_clones, solution_clones,
};
use super::support::{
    director, dynamic_slot, dynamic_slot_for, initial_plan, selector, static_slot, static_slot_for,
    ListPlan, PositionMetric, ALL_KINDS,
};

type RuntimeMove<'a> = RuntimeListMove<'a, ListPlan, usize, PositionMetric, PositionMetric>;

#[test]
fn change_owners_are_unique_and_sorted_in_both_directions() {
    let kind = ListLeafKind::Change;
    let selector = selector(kind, static_slot_for(kind), Some(71));
    let director = director(initial_plan());
    let mut state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &director,
        Default::default(),
    );
    let mut seen = [false; 3];
    while let Some(candidate) = cursor.next_owned_candidate(director.working_solution()) {
        let RuntimeListRecipe::Change { coordinates, .. } = candidate.recipe() else {
            panic!("expected a change");
        };
        let a = coordinates.source_entity;
        let b = coordinates.destination_entity;
        let expected = match a.cmp(&b) {
            std::cmp::Ordering::Less => (0, &[a, b][..]),
            std::cmp::Ordering::Equal => (1, &[a][..]),
            std::cmp::Ordering::Greater => (2, &[b, a][..]),
        };
        seen[expected.0] = true;
        assert_eq!(candidate.owners(), expected.1);
    }
    assert_eq!(seen, [true; 3]);
}

#[test]
fn runtime_list_candidates_do_not_retain_dynamic_access_copies() {
    for kind in ALL_KINDS {
        let (slot, access) = super::support::tracked_dynamic_slot(kind);
        let crate::builder::context::RuntimeListSlot::Dynamic(original) = slot.access() else {
            panic!("expected a dynamic slot")
        };
        let original = std::ptr::from_ref(&*original);
        let baseline = std::sync::Arc::strong_count(&access);
        let selector = selector(kind, slot, Some(71));
        let mut director = director(initial_plan());
        assert_eq!(
            std::sync::Arc::strong_count(&access),
            baseline,
            "{kind:?} freeze"
        );
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &director,
            Default::default(),
        );
        assert_eq!(
            std::sync::Arc::strong_count(&access),
            baseline,
            "{kind:?} cursor open"
        );
        let mut moves = Vec::new();
        while let Some(candidate) = cursor.next_owned_candidate(director.working_solution()) {
            moves.push(candidate);
            assert_eq!(
                std::sync::Arc::strong_count(&access),
                baseline,
                "{kind:?} candidate emission"
            );
        }
        assert!(!moves.is_empty(), "{kind:?} must exercise its emitter");
        drop(cursor);
        let candidate = first_doable(&selector, &mut director);
        let check = || {
            let carrier = super::super::recipe::recipe_access(candidate.recipe());
            let super::super::move_access::MoveAccessRef::Dynamic(view) = carrier.view() else {
                panic!("expected dynamic hooks")
            };
            assert!(std::ptr::eq(view.slot, original));
            assert_eq!(std::sync::Arc::strong_count(&access), baseline, "{kind:?}");
        };
        check();
        let mut budget = crate::heuristic::r#move::list_kernel::RepairBudget::new(&|| false, None);
        let undo = candidate.trial(&mut director, &mut budget);
        check();
        let mut retained = None;
        candidate.undo_trial(&mut director, undo, &mut retained);
        check();
        assert_eq!(director.working_solution().routes, initial_plan().routes);
    }
}

fn first_doable<'a>(
    selector: &'a super::support::SelectorFixture,
    score_director: &mut solverforge_scoring::ScoreDirector<ListPlan, ()>,
) -> RuntimeMove<'a> {
    let mut stream_state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut stream_state,
        &selector.providers,
        score_director,
        crate::heuristic::selector::move_selector::MoveStreamContext::default(),
    );
    loop {
        let id = cursor
            .next_candidate(score_director.working_solution())
            .expect("test neighborhood must contain a doable candidate");
        let doable = cursor
            .candidate(id)
            .expect("newly emitted candidate remains borrowable")
            .is_doable(score_director);
        if doable {
            return cursor.take_candidate(id);
        }
        assert!(cursor.release_candidate(id));
    }
}

fn change_source_value(move_: &RuntimeMove, plan: &ListPlan) -> usize {
    let RuntimeListRecipe::Change { coordinates, .. } = move_.recipe() else {
        panic!("source-key regression must use a change recipe");
    };
    plan.routes[coordinates.source_entity][coordinates.source_position]
}

#[test]
fn every_list_family_applies_and_undoes_for_typed_and_dynamic_slots() {
    for kind in ALL_KINDS {
        for (source, slot) in [
            ("typed", static_slot_for(kind)),
            ("dynamic", dynamic_slot_for(kind)),
        ] {
            let selector = selector(kind, slot, Some(71));
            let mut score_director = director(initial_plan());
            let runtime_move = first_doable(&selector, &mut score_director);
            let before = score_director.working_solution().clone();

            assert!(
                runtime_move.is_doable(&score_director),
                "{kind:?}/{source} remains doable"
            );
            let undo = runtime_move.do_move(&mut score_director);
            runtime_move.undo_move(&mut score_director, undo);
            assert_eq!(
                score_director.working_solution().routes,
                before.routes,
                "{kind:?}/{source} undo restores every route"
            );
            assert_eq!(
                score_director.working_solution().elements,
                before.elements,
                "{kind:?}/{source} undo preserves element inventory"
            );
        }
    }
}

#[test]
fn typed_and_dynamic_moves_keep_trace_identity_while_tabu_uses_source_identity() {
    for kind in ALL_KINDS {
        let typed_selector = selector(kind, static_slot_for(kind), Some(71));
        let dynamic_selector = selector(kind, dynamic_slot_for(kind), Some(71));
        let mut typed_director = director(initial_plan());
        let mut dynamic_director = director(initial_plan());
        let typed = first_doable(&typed_selector, &mut typed_director);
        let dynamic = first_doable(&dynamic_selector, &mut dynamic_director);
        let slot = if kind == ListLeafKind::Precedence {
            super::support::precedence_native_slot()
        } else {
            super::support::native_slot()
        };
        let generated_selector = selector(
            kind,
            super::support::Slot::from_static(slot.with_generated_list_access(), 0),
            Some(71),
        );
        let mut generated_director = director(initial_plan());
        let generated = first_doable(&generated_selector, &mut generated_director);
        assert_eq!(
            typed.candidate_trace_identity(),
            generated.candidate_trace_identity(),
            "{kind:?} generated trace"
        );
        assert_eq!(
            typed.tabu_signature(&typed_director),
            generated.tabu_signature(&generated_director),
            "{kind:?} generated tabu"
        );

        assert_eq!(
            typed.candidate_trace_identity(),
            dynamic.candidate_trace_identity(),
            "{kind:?} trace identity"
        );
        assert_eq!(
            dynamic.tabu_signature(&dynamic_director),
            dynamic.tabu_signature(&dynamic_director),
            "{kind:?} dynamic tabu is stable"
        );
    }

    let typed_selector = selector(ListLeafKind::Change, static_slot(), Some(71));
    let dynamic_selector = selector(ListLeafKind::Change, dynamic_slot(), Some(71));
    let mut typed_director = director(initial_plan());
    let mut dynamic_director = director(initial_plan());
    let typed = first_doable(&typed_selector, &mut typed_director);
    let dynamic = first_doable(&dynamic_selector, &mut dynamic_director);
    let typed_value = change_source_value(&typed, typed_director.working_solution());
    let dynamic_value = change_source_value(&dynamic, dynamic_director.working_solution());
    assert_eq!(typed_value, dynamic_value);

    let typed_value_id = typed
        .tabu_signature(&typed_director)
        .destination_value_tokens[0]
        .value_id;
    let dynamic_value_id = dynamic
        .tabu_signature(&dynamic_director)
        .destination_value_tokens[0]
        .value_id;
    assert_eq!(typed_value_id, encode_option_debug(Some(&typed_value)));
    assert_eq!(
        dynamic_value_id,
        encode_runtime_dynamic_list_source(dynamic_value)
    );
    assert_ne!(
        dynamic_value_id,
        encode_option_debug(Some(&RuntimeListElement::<usize>::Dynamic(dynamic_value))),
        "the internal dynamic wrapper must never define a tabu value ID"
    );
}

#[test]
fn borrowed_candidates_release_once_and_selected_moves_outlive_every_cursor() {
    for kind in ALL_KINDS {
        let selector = selector(kind, static_slot_for(kind), Some(71));
        let score_director = director(initial_plan());
        let selected = {
            let mut stream_state = selector.selector.new_stream_state();
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut stream_state,
                &selector.providers,
                &score_director,
                crate::heuristic::selector::move_selector::MoveStreamContext::default(),
            );
            let rejected = cursor
                .next_candidate(score_director.working_solution())
                .unwrap_or_else(|| panic!("{kind:?} has a first candidate"));
            assert!(cursor.candidate(rejected).is_some());
            assert!(cursor.release_candidate(rejected));
            assert!(cursor.candidate(rejected).is_none());
            assert!(!cursor.release_candidate(rejected));
            cursor
                .next_owned_candidate(score_director.working_solution())
                .unwrap_or_else(|| panic!("{kind:?} retains an owned candidate after release"))
        };
        assert!(
            selected.candidate_trace_identity().is_some(),
            "{kind:?} owns trace data"
        );
    }
}

#[test]
fn cursor_setup_and_enumeration_never_clone_solutions() {
    for kind in ALL_KINDS {
        let selector = selector(kind, static_slot_for(kind), Some(71));
        let score_director = director(initial_plan());
        let mut stream_state = selector.selector.new_stream_state();
        reset_solution_clones();

        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut stream_state,
            &selector.providers,
            &score_director,
            crate::heuristic::selector::move_selector::MoveStreamContext::default(),
        );
        let setup_clones = solution_clones();
        assert_eq!(setup_clones, 0, "{kind:?} setup clone count");

        while let Some(id) = cursor.next_candidate(score_director.working_solution()) {
            assert!(cursor.release_candidate(id));
        }
        assert_eq!(
            solution_clones(),
            setup_clones,
            "{kind:?} candidate enumeration must not clone the solution"
        );
    }
}

#[test]
fn candidate_enumeration_never_clones_full_slot_meters() {
    for kind in ALL_KINDS {
        let selector = selector(kind, static_slot_for(kind), Some(71));
        let score_director = director(initial_plan());
        let mut stream_state = selector.selector.new_stream_state();
        reset_meter_clones();

        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut stream_state,
            &selector.providers,
            &score_director,
            crate::heuristic::selector::move_selector::MoveStreamContext::default(),
        );
        assert_eq!(
            meter_clones(),
            0,
            "{kind:?} cursor setup borrows plan meters"
        );

        let mut count = 0;
        while let Some(id) = cursor.next_candidate(score_director.working_solution()) {
            assert!(cursor.release_candidate(id));
            count += 1;
        }
        assert!(count > 0, "{kind:?} exercises candidate enumeration");
        assert_eq!(
            meter_clones(),
            0,
            "{kind:?} enumeration borrows plan meters"
        );
    }
}
