use crate::heuristic::r#move::k_opt_reconnection::KOptReconnection;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::dynamic_list_change::DynamicListChangeMoveSelector;
use crate::heuristic::selector::entity::FromSolutionEntitySelector;
use crate::heuristic::selector::list_change::ListChangeMoveSelector;
use crate::heuristic::selector::list_permute::ListPermuteMoveSelector;
use crate::heuristic::selector::move_selector::{MoveCursor, MoveSelector, MoveStreamContext};

use super::super::super::super::graph::ListLeafKind;
use super::super::spec::RuntimeListRecipe;
use super::support::{
    config, director, dynamic_slot, dynamic_slot_for, dynamic_variable_slot, initial_plan,
    list_get, list_len, native_slot, selector, static_slot, static_slot_for, ListPlan, ALL_KINDS,
};

#[derive(Debug, PartialEq, Eq)]
enum RecipeSignature {
    Change(usize, usize, usize, usize),
    Swap(usize, usize, usize, usize),
    Permute(usize, usize, usize, Vec<usize>),
    Reverse(usize, usize, usize),
    SublistChange(usize, usize, usize, usize, usize),
    SublistSwap(usize, usize, usize, usize, usize, usize),
    KOpt(usize, Vec<(usize, usize)>, KOptReconnection),
    Ruin(Vec<(usize, Vec<usize>)>),
    MultiSwap(Vec<(usize, usize, usize)>),
}

fn signatures(
    kind: ListLeafKind,
    selector: super::support::SelectorFixture,
    context: MoveStreamContext,
) -> Vec<RecipeSignature> {
    let score_director = director(initial_plan());
    let mut stream_state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut stream_state,
        &selector.providers,
        &score_director,
        context,
    );
    let mut signatures = Vec::new();
    while let Some(move_) = cursor.next_owned_candidate(score_director.working_solution()) {
        signatures.push(signature(move_.into_recipe()));
    }
    assert!(matches!(kind, ListLeafKind::Change | ListLeafKind::Ruin) || !signatures.is_empty());
    signatures
}

fn change_signature(
    source_entity: usize,
    source_position: usize,
    destination_entity: usize,
    destination_position: usize,
) -> RecipeSignature {
    RecipeSignature::Change(
        source_entity,
        source_position,
        destination_entity,
        destination_position,
    )
}

fn native_change_signatures(context: MoveStreamContext) -> Vec<RecipeSignature> {
    let score_director = director(initial_plan());
    let slot = native_slot();
    let mut cursor = ListChangeMoveSelector::new(
        FromSolutionEntitySelector::new(0),
        list_len,
        list_get,
        slot.list_remove,
        slot.list_insert,
        "visits",
        0,
    )
    .open_cursor_with_context(&score_director, context);
    let solution = score_director.working_solution();
    let mut signatures_out = Vec::new();
    while let Some(move_) = cursor.next_owned_candidate(solution) {
        signatures_out.push(change_signature(
            move_.source_entity_index(),
            move_.source_position(),
            move_.dest_entity_index(),
            move_.dest_position(),
        ));
    }
    signatures_out
}

fn direct_dynamic_change_signatures(context: MoveStreamContext) -> Vec<RecipeSignature> {
    let score_director = director(initial_plan());
    let mut cursor = DynamicListChangeMoveSelector::new(dynamic_variable_slot())
        .open_cursor_with_context(&score_director, context);
    let solution = score_director.working_solution();
    let mut signatures_out = Vec::new();
    while let Some(move_) = cursor.next_owned_candidate(solution) {
        signatures_out.push(change_signature(
            move_.source_entity_index(),
            move_.source_position(),
            move_.dest_entity_index(),
            move_.dest_position(),
        ));
    }
    signatures_out
}

#[test]
fn every_compiled_list_family_preserves_typed_dynamic_recipe_order() {
    let context = MoveStreamContext::new(7, 41, Some(256));
    for kind in ALL_KINDS {
        let typed = signatures(
            kind,
            selector(kind, static_slot_for(kind), Some(97)),
            context,
        );
        let dynamic = signatures(
            kind,
            selector(kind, dynamic_slot_for(kind), Some(97)),
            context,
        );
        assert!(!typed.is_empty(), "{kind:?} must yield test recipes");
        if kind != ListLeafKind::Change {
            assert_eq!(
                typed, dynamic,
                "{kind:?} canonical typed/dynamic recipe sequence"
            );
        }
    }
}

#[test]
fn change_keeps_each_public_carrier_seeded_order_profile() {
    let context = MoveStreamContext::new(5, 89, Some(64));
    let static_runtime = signatures(
        ListLeafKind::Change,
        selector(ListLeafKind::Change, static_slot(), Some(97)),
        context,
    );
    let dynamic_runtime = signatures(
        ListLeafKind::Change,
        selector(ListLeafKind::Change, dynamic_slot(), Some(97)),
        context,
    );
    assert_eq!(static_runtime, native_change_signatures(context));
    assert_eq!(dynamic_runtime, direct_dynamic_change_signatures(context));
}

#[test]
fn change_carrier_profiles_keep_candidate_trace_identity() {
    let context = MoveStreamContext::new(5, 89, Some(64));
    let static_director = director(initial_plan());
    let native_slot = native_slot();
    let mut static_cursor = ListChangeMoveSelector::new(
        FromSolutionEntitySelector::new(0),
        list_len,
        list_get,
        native_slot.list_remove,
        native_slot.list_insert,
        "visits",
        0,
    )
    .open_cursor_with_context(&static_director, context);
    let static_native = static_cursor
        .next_owned_candidate(static_director.working_solution())
        .expect("native static change emits a candidate");
    let static_runtime_selector = selector(ListLeafKind::Change, static_slot(), Some(97));
    let mut static_runtime_cursor = static_runtime_selector.selector.open_cursor_with_context(
        &static_runtime_selector.providers,
        &static_director,
        context,
    );
    let static_runtime = static_runtime_cursor
        .next_owned_candidate(static_director.working_solution())
        .expect("runtime static change emits a candidate");
    assert_eq!(
        static_runtime.candidate_trace_identity(),
        static_native.candidate_trace_identity()
    );

    let dynamic_director = director(initial_plan());
    let mut dynamic_native_cursor = DynamicListChangeMoveSelector::new(dynamic_variable_slot())
        .open_cursor_with_context(&dynamic_director, context);
    let dynamic_native = dynamic_native_cursor
        .next_owned_candidate(dynamic_director.working_solution())
        .expect("direct dynamic change emits a candidate");
    let dynamic_runtime_selector = selector(ListLeafKind::Change, dynamic_slot(), Some(97));
    let mut dynamic_runtime_cursor = dynamic_runtime_selector.selector.open_cursor_with_context(
        &dynamic_runtime_selector.providers,
        &dynamic_director,
        context,
    );
    let dynamic_runtime = dynamic_runtime_cursor
        .next_owned_candidate(dynamic_director.working_solution())
        .expect("runtime dynamic change emits a candidate");
    assert_eq!(
        dynamic_runtime.candidate_trace_identity(),
        dynamic_native.candidate_trace_identity()
    );
}

#[test]
fn seeded_runtime_ruin_batches_are_reproducible_without_a_second_enumerator() {
    let context = MoveStreamContext::new(3, 99, Some(10));
    let first = signatures(
        ListLeafKind::Ruin,
        selector(ListLeafKind::Ruin, static_slot(), Some(1_337)),
        context,
    );
    let second = signatures(
        ListLeafKind::Ruin,
        selector(ListLeafKind::Ruin, static_slot(), Some(1_337)),
        context,
    );
    assert_eq!(first, second);
    assert_eq!(first.len(), 3);
}

#[test]
#[should_panic(
    expected = "runtime list ruin leaves must be opened through their persistent composed stream state"
)]
fn direct_list_ruin_open_cannot_reset_the_per_solve_stream() {
    let selector = selector(ListLeafKind::Ruin, static_slot(), Some(1_337));
    let score_director = director(initial_plan());
    let _ = selector
        .selector
        .open_cursor(&selector.providers, &score_director);
}

#[test]
fn permute_keeps_native_entity_order_for_noncanonical_context() {
    let context = MoveStreamContext::new(23, 71, Some(64));
    let score_director = director(initial_plan());
    let slot = native_slot();
    let mut cursor = ListPermuteMoveSelector::new(
        FromSolutionEntitySelector::new(0),
        2,
        3,
        list_len,
        list_get,
        slot.sublist_remove,
        slot.sublist_insert,
        "visits",
        0,
    )
    .open_cursor_with_context(&score_director, context);
    let solution = score_director.working_solution();
    let mut native = Vec::new();
    while let Some(move_) = cursor.next_owned_candidate(solution) {
        native.push(RecipeSignature::Permute(
            move_.entity_index(),
            move_.start(),
            move_.end(),
            move_.permutation().to_vec(),
        ));
    }
    let runtime = signatures(
        ListLeafKind::Permute,
        selector(ListLeafKind::Permute, static_slot(), Some(97)),
        context,
    );
    assert_eq!(runtime, native);
    assert!(matches!(
        config(ListLeafKind::Permute),
        solverforge_config::MoveSelectorConfig::ListPermuteMoveSelector(_)
    ));
}

#[test]
fn generated_swap_counts_cycle_dfs_visits_before_scoring() {
    use super::support::Slot;
    use crate::heuristic::selector::precedence_route::CYCLE_DFS_VISITS;

    let first = |len, slot: Slot| {
        let mut plan = initial_plan();
        plan.elements = (0..len).collect();
        plan.routes = vec![(0..len).collect()];
        let d = director(plan);
        let selector = selector(ListLeafKind::Swap, slot, None);
        let mut cursor = selector.selector.open_cursor(&selector.providers, &d);
        CYCLE_DFS_VISITS.set(0);
        let candidate = cursor
            .pull_move(d.working_solution(), &mut ())
            .map(|m| signature(m.into_recipe()));
        (candidate, CYCLE_DFS_VISITS.replace(0))
    };
    for len in [4, 512] {
        // Both sizes change just two joins. Probing 1→0 visits 0 alone;
        // probing 0→2 then walks the entire unchanged suffix.
        let slot = native_slot().with_precedence_hooks(Some(|_, _| 1), Some(|_, _, _| {}));
        let (candidate, visits) =
            first(len, Slot::from_static(slot.with_generated_list_access(), 0));
        assert_eq!(candidate, Some(RecipeSignature::Swap(0, 0, 0, 1)));
        assert_eq!(visits, len - 1);
        let plain = Slot::from_static(native_slot().with_generated_list_access(), 0);
        assert_eq!(first(len, plain), (candidate, 0));
    }
    // Fixed 0→1 survives removal of the route arc. The only swap reaches
    // its target and is rejected, so even an empty pull accounts for work.
    let fixed = super::support::precedence_native_slot().with_generated_list_access();
    assert_eq!(first(2, Slot::from_static(fixed, 0)), (None, 2));
}

#[test]
fn precedence_retry_after_rejected_swaps_preserves_the_first_legal_move() {
    struct Cut {
        polls: usize,
        stop: usize,
    }
    impl crate::stats::choice::Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.polls += 1;
            self.polls >= self.stop
        }
    }
    let mut plan = initial_plan();
    // The first three adjacent swaps violate fixed arcs, but 3 and 4 are independent.
    plan.routes = vec![(0..8).collect()];
    let d = director(plan);
    let kind = ListLeafKind::Precedence;
    let solution = d.working_solution();
    for slot in [static_slot_for(kind), dynamic_slot_for(kind)] {
        let selector = selector(kind, slot, Some(97));
        for context in [
            MoveStreamContext::default(),
            MoveStreamContext::new(5, 89, Some(64)),
        ] {
            let open = || {
                selector
                    .selector
                    .open_cursor_with_context(&selector.providers, &d, context)
            };
            let mut reference = open();
            let expected: Vec<_> = std::iter::from_fn(|| reference.next_owned_candidate(solution))
                .map(|m| signature(m.into_recipe()))
                .collect();
            assert!(!expected.is_empty());
            let mut counter = Cut {
                polls: 0,
                stop: usize::MAX,
            };
            assert!(open().pull_move(solution, &mut counter).is_some());
            for stop in 1..=counter.polls {
                let mut cursor = open();
                assert!(cursor
                    .pull_move(solution, &mut Cut { polls: 0, stop })
                    .is_none());
                let actual = std::iter::from_fn(|| cursor.pull_move(solution, &mut ()))
                    .map(|m| signature(m.into_recipe()));
                assert_eq!(actual.collect::<Vec<_>>(), expected, "cut at poll {stop}");
            }
        }
    }
}

#[test]
fn precedence_open_defers_and_interrupts_each_input_scan() {
    use super::clone_tracking::{reset_solution_clones, solution_clones};
    use super::support::Slot;
    use std::cell::Cell;
    thread_local! { static READS: Cell<[usize; 4]> = const { Cell::new([0; 4]) }; }
    fn read(stage: usize) {
        let mut counts = READS.get();
        counts[stage] += 1;
        READS.set(counts);
    }
    struct Cut(usize);
    impl crate::stats::choice::Observe for Cut {
        fn stopped(&mut self) -> bool {
            READS.get()[self.0] >= 3
        }
    }
    let mut slot = native_slot().with_precedence_hooks(
        Some(|_, _| {
            read(3);
            1
        }),
        Some(|_, _, _| read(1)),
    );
    slot.index_to_element = |plan, index| {
        read(0);
        plan.elements[index]
    };
    slot.list_get = |plan, owner, pos| {
        read(2);
        list_get(plan, owner, pos)
    };
    let selector = selector(ListLeafKind::Precedence, Slot::from_static(slot, 0), None);
    let d = director(initial_plan());
    reset_solution_clones();
    for stage in 0..4 {
        READS.set([0; 4]);
        let mut cursor = selector.selector.open_cursor(&selector.providers, &d);
        assert_eq!(READS.get(), [0; 4]);
        assert!(cursor
            .pull_move(d.working_solution(), &mut Cut(stage))
            .is_none());
        assert_eq!(READS.get()[stage], 3);
        assert!(READS.get()[stage + 1..].iter().all(|&n| n == 0));
        READS.set([0; 4]);
        while cursor.pull_move(d.working_solution(), &mut ()).is_some() {}
        assert_eq!(READS.get(), [8, 8, 8, 8]);
    }
    assert_eq!(solution_clones(), 0);
}

fn signature<DM, IDM>(recipe: RuntimeListRecipe<'_, ListPlan, usize, DM, IDM>) -> RecipeSignature {
    match recipe {
        RuntimeListRecipe::Change { coordinates, .. } => RecipeSignature::Change(
            coordinates.source_entity,
            coordinates.source_position,
            coordinates.destination_entity,
            coordinates.destination_position,
        ),
        RuntimeListRecipe::Swap { coordinates, .. } => RecipeSignature::Swap(
            coordinates.first_entity,
            coordinates.first_position,
            coordinates.second_entity,
            coordinates.second_position,
        ),
        RuntimeListRecipe::Permute {
            coordinates,
            permutation,
            ..
        } => RecipeSignature::Permute(
            coordinates.entity,
            coordinates.start,
            coordinates.end,
            permutation.into_vec(),
        ),
        RuntimeListRecipe::Reverse { coordinates, .. } => {
            RecipeSignature::Reverse(coordinates.entity, coordinates.start, coordinates.end)
        }
        RuntimeListRecipe::SublistChange { coordinates, .. } => RecipeSignature::SublistChange(
            coordinates.source_entity_index,
            coordinates.source_range.start,
            coordinates.source_range.end,
            coordinates.dest_entity_index,
            coordinates.dest_position,
        ),
        RuntimeListRecipe::SublistSwap { coordinates, .. } => RecipeSignature::SublistSwap(
            coordinates.first_entity_index,
            coordinates.first_range.start,
            coordinates.first_range.end,
            coordinates.second_entity_index,
            coordinates.second_range.start,
            coordinates.second_range.end,
        ),
        RuntimeListRecipe::KOpt {
            entity,
            cuts,
            reconnection,
            ..
        } => RecipeSignature::KOpt(
            entity,
            cuts.into_iter()
                .map(|cut| (cut.entity_index(), cut.position()))
                .collect(),
            reconnection,
        ),
        RuntimeListRecipe::Ruin { sources, .. } => RecipeSignature::Ruin(
            sources
                .iter()
                .map(|(entity, positions)| (entity, positions.to_vec()))
                .collect(),
        ),
        RuntimeListRecipe::MultiSwap { coordinates, .. } => {
            RecipeSignature::MultiSwap(coordinates.into_vec())
        }
        RuntimeListRecipe::Repartition { .. } => {
            unreachable!("parity fixtures use explicit selectors")
        }
        RuntimeListRecipe::GroupChange { .. }
        | RuntimeListRecipe::GroupSwap { .. }
        | RuntimeListRecipe::GroupRuin { .. } => {
            unreachable!("parity fixtures declare no element groups")
        }
    }
}
