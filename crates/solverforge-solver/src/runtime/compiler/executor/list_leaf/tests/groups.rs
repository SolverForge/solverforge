//! Group change, group swap, grouped ruin and the pinning of grouped
//! elements in the other list families.

use std::num::NonZeroU8;

use solverforge_config::{
    ListGroupChangeMoveConfig, ListRuinMoveSelectorConfig, MoveSelectorConfig, SelectionOrder,
};

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};

use super::super::super::super::graph::ListLeafKind;
use super::super::spec::RuntimeListRecipe;
use super::support::SelectorFixture;
use super::support::{director, initial_plan, native_slot, ListPlan, Slot};

/// Elements below `GROUPED` pair up as (0, 1), (2, 3); the rest are alone.
const GROUPED: usize = 8;

fn pairs(_: &ListPlan, element: &usize, members: &mut Vec<usize>) {
    if *element < GROUPED {
        let first = element - element % 2;
        members.extend([first, first + 1]);
    }
}

fn first_pair_only(_: &ListPlan, element: &usize, members: &mut Vec<usize>) {
    if *element < 2 {
        members.extend([0, 1]);
    }
}

fn grouped_slot(hook: fn(&ListPlan, &usize, &mut Vec<usize>)) -> Slot {
    Slot::from_static(native_slot().with_element_group_fn(Some(hook)), 0)
}

type Selector = SelectorFixture;

fn selector(kind: ListLeafKind, config: MoveSelectorConfig, slot: Slot) -> Selector {
    SelectorFixture::new(kind, &config, vec![slot], Some(7))
}

fn group_change(max_member_distance: Option<u8>) -> MoveSelectorConfig {
    MoveSelectorConfig::ListGroupChangeMoveSelector(ListGroupChangeMoveConfig {
        selection_order: Some(SelectionOrder::Original),
        max_member_distance: max_member_distance.and_then(NonZeroU8::new),
        ..ListGroupChangeMoveConfig::default()
    })
}

/// Every pair sits on one route with its first member first.
fn assert_pairs_together(routes: &[Vec<usize>], pair_count: usize) {
    for pair in 0..pair_count {
        let (first, second) = (2 * pair, 2 * pair + 1);
        let route = routes
            .iter()
            .find(|route| route.contains(&first))
            .expect("every element stays assigned");
        let first_position = route.iter().position(|&element| element == first).unwrap();
        let second_position = route.iter().position(|&element| element == second);
        assert!(
            second_position.is_some_and(|second_position| first_position < second_position),
            "pair ({first}, {second}) split or reordered in {routes:?}"
        );
    }
    let mut all: Vec<usize> = routes.iter().flatten().copied().collect();
    all.sort_unstable();
    assert_eq!(
        all,
        (0..8).collect::<Vec<_>>(),
        "every element exactly once"
    );
}

/// Applies and undoes every doable candidate; returns how many there were.
fn exercise(selector: &Selector, pair_count: usize, kind: &str) -> usize {
    let mut score_director = director(initial_plan());
    let initial = score_director.working_solution().routes.clone();
    let mut stream_state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut stream_state,
        &selector.providers,
        &score_director,
        MoveStreamContext::default(),
    );
    let mut moves = Vec::new();
    while let Some(candidate) = cursor.next_owned_candidate(score_director.working_solution()) {
        moves.push(candidate);
    }
    let mut doable = 0;
    for candidate in moves {
        if !candidate.is_doable(&score_director) {
            continue;
        }
        doable += 1;
        let undo = candidate.do_move(&mut score_director);
        assert_pairs_together(&score_director.working_solution().routes, pair_count);
        assert_ne!(
            score_director.working_solution().routes,
            initial,
            "{kind} candidate {candidate:?} changed nothing"
        );
        candidate.undo_move(&mut score_director, undo);
        assert_eq!(
            score_director.working_solution().routes,
            initial,
            "{kind} undo restores the lists"
        );
    }
    doable
}

#[test]
fn grouped_sizing_counts_draws_without_emitting_moves() {
    use super::super::group_emission::GROUP_EMISSIONS;

    let d = director(initial_plan());
    for (kind, config, expected) in [
        (ListLeafKind::GroupChange, group_change(None), 80),
        (ListLeafKind::GroupChange, group_change(Some(1)), 28),
        (
            ListLeafKind::GroupSwap,
            MoveSelectorConfig::ListGroupSwapMoveSelector(Default::default()),
            4,
        ),
    ] {
        let fixture = selector(kind, config, grouped_slot(pairs));
        GROUP_EMISSIONS.set(0);
        assert_eq!(fixture.selector.size(&fixture.providers, &d), expected);
        assert_eq!(GROUP_EMISSIONS.get(), 0);

        let mut cursor = fixture.selector.open_cursor(&fixture.providers, &d);
        let actual = std::iter::from_fn(|| cursor.pull_move(d.working_solution(), &mut ())).count();
        assert_eq!(actual, expected);
        assert_eq!(GROUP_EMISSIONS.get(), actual);
    }
}

#[test]
fn group_change_moves_every_pair_jointly_to_every_placement() {
    // Per pair: 5 other placements on its own route, 15 on the other one.
    let all = selector(
        ListLeafKind::GroupChange,
        group_change(None),
        grouped_slot(pairs),
    );
    assert_eq!(exercise(&all, 4, "group change"), 4 * (5 + 15));
    // Adjacent members only: 2 on its own route, 5 on the other one.
    let adjacent = selector(
        ListLeafKind::GroupChange,
        group_change(Some(1)),
        grouped_slot(pairs),
    );
    assert_eq!(exercise(&adjacent, 4, "adjacent group change"), 4 * (2 + 5));
}

#[test]
fn group_swap_exchanges_equal_groups_between_owners() {
    let swap = selector(
        ListLeafKind::GroupSwap,
        MoveSelectorConfig::ListGroupSwapMoveSelector(Default::default()),
        grouped_slot(pairs),
    );
    // Pairs (0, 1) and (2, 3) on route 0 against (4, 5) and (6, 7).
    assert_eq!(exercise(&swap, 4, "group swap"), 4);
}

#[test]
fn grouped_ruin_takes_whole_groups_and_recreates_them_together() {
    let ruin = selector(
        ListLeafKind::Ruin,
        MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
            min_ruin_count: 1,
            max_ruin_count: 3,
            moves_per_step: Some(12),
            max_member_distance: NonZeroU8::new(2),
            ..ListRuinMoveSelectorConfig::default()
        }),
        grouped_slot(first_pair_only),
    );
    let mut score_director = director(initial_plan());
    let initial = score_director.working_solution().routes.clone();
    let mut stream_state = ruin.selector.new_stream_state();
    let mut cursor = ruin.selector.open_cursor_with_stream_state(
        &mut stream_state,
        &ruin.providers,
        &score_director,
        MoveStreamContext::default(),
    );
    let mut grouped_ruins = 0;
    while let Some(candidate) = cursor.next_owned_candidate(score_director.working_solution()) {
        let RuntimeListRecipe::GroupRuin { plan, .. } = candidate.recipe() else {
            panic!("a grouped slot ruins through grouped plans");
        };
        // A ruined member brings its partner along as one unit.
        let ruined: Vec<usize> = plan
            .removed
            .iter()
            .map(|&(entity, position)| initial[entity][position])
            .collect();
        if ruined.contains(&0) || ruined.contains(&1) {
            grouped_ruins += 1;
            assert!(ruined.contains(&0) && ruined.contains(&1), "{ruined:?}");
        }
        assert!(candidate.is_doable(&score_director));
        let undo = candidate.do_move(&mut score_director);
        assert_pairs_together(&score_director.working_solution().routes, 1);
        let mut replica = director(initial_plan());
        candidate.replay(candidate.placements(&undo).unwrap(), &mut replica);
        assert_eq!(
            replica.working_solution().routes,
            score_director.working_solution().routes
        );
        for limit in [0, 1, 2] {
            let mut worker = director(initial_plan());
            let mut budget =
                crate::heuristic::r#move::list_kernel::RepairBudget::new(&|| false, Some(limit));
            let discarded = candidate.trial(&mut worker, &mut budget);
            assert!(budget.interrupted);
            assert_eq!(budget.record.scores, limit);
            assert!(candidate.left_solution_unchanged(&discarded));
            assert_eq!(worker.working_solution().routes, initial);
        }
        candidate.undo_move(&mut score_director, undo);
        assert_eq!(score_director.working_solution().routes, initial);
    }
    assert!(grouped_ruins > 0, "some ruin drew the pair");
}

#[test]
fn single_element_moves_keep_grouped_elements_on_their_owner() {
    let change = selector(
        ListLeafKind::Change,
        super::support::config(ListLeafKind::Change),
        grouped_slot(first_pair_only),
    );
    let score_director = director(initial_plan());
    let mut stream_state = change.selector.new_stream_state();
    let mut cursor = change.selector.open_cursor_with_stream_state(
        &mut stream_state,
        &change.providers,
        &score_director,
        MoveStreamContext::default(),
    );
    let mut crossings = 0;
    while let Some(candidate) = cursor.next_owned_candidate(score_director.working_solution()) {
        let RuntimeListRecipe::Change { coordinates, .. } = candidate.into_recipe() else {
            panic!("list change emits change recipes");
        };
        let element = initial_plan().routes[coordinates.source_entity][coordinates.source_position];
        if coordinates.source_entity != coordinates.destination_entity {
            assert!(element >= 2, "grouped element {element} left its owner");
            crossings += 1;
        }
    }
    assert!(crossings > 0, "ungrouped elements still change owner");
}
fn whole(slot: Slot) -> Selector {
    selector(
        ListLeafKind::Ruin,
        MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default()),
        slot,
    )
}

#[test]
fn group_cannot_split_and_failed_elimination_restores_all_owners() {
    for (grouped, slot) in [
        (true, grouped_slot(pairs)),
        (false, Slot::from_static(native_slot(), 0)),
    ] {
        let selector = whole(slot);
        let mut initial = initial_plan();
        initial.routes.push(Vec::new());
        let mut d = director(initial.clone());
        let mut stream = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut stream,
            &selector.providers,
            &d,
            MoveStreamContext::default().with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_eliminate");
        assert!(m.is_doable(&d));
        let mut full = crate::heuristic::r#move::list_kernel::RepairBudget::new(&|| false, None);
        let undo = m.trial(&mut d, &mut full);
        assert!(d.working_solution().routes[0].is_empty());
        assert!(d.working_solution().routes[2].is_empty());
        let mut replica = director(initial.clone());
        m.replay(m.placements(&undo).unwrap(), &mut replica);
        assert_eq!(
            d.working_solution().routes,
            replica.working_solution().routes
        );
        if grouped {
            assert_pairs_together(&d.working_solution().routes, 4);
        }
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial.routes);
        assert!(full.record.scores > 1);
        for limit in 0..full.record.scores {
            let mut budget =
                crate::heuristic::r#move::list_kernel::RepairBudget::new(&|| false, Some(limit));
            let undo = m.trial(&mut d, &mut budget);
            assert!(budget.interrupted && m.left_solution_unchanged(&undo));
            assert_eq!(d.working_solution().routes, initial.routes);
        }
    }
}

#[test]
fn fixed_owner_prevents_elimination() {
    for restricted in [0, usize::MAX] {
        let slot = if restricted == 0 {
            native_slot().with_element_owner_fn(Some(|_, &e| (e == 2).then_some(0)))
        } else {
            native_slot().with_element_owner_fn(Some(|_, &e| (e == 2).then_some(usize::MAX)))
        };
        let selector = whole(Slot::from_static(slot, 0));
        let d = director(initial_plan());
        for (step, adaptive) in [(0, true), (1, true), (0, false)] {
            let mut stream = selector.selector.new_stream_state();
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut stream,
                &selector.providers,
                &d,
                MoveStreamContext::new(step, 3, None).with_adaptive_defaults(adaptive),
            );
            let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
            if adaptive && step == 0 {
                assert!(m.is_doable(&d));
                let RuntimeListRecipe::GroupRuin { plan, .. } = m.into_recipe() else {
                    panic!()
                };
                assert!(plan.eliminate && plan.removed.iter().all(|&(owner, _)| owner == 1));
            } else {
                assert_eq!(m.telemetry_label(), "runtime_list_ruin");
            }
        }
    }
}
fn three_pairs(plan: &ListPlan, element: &usize, members: &mut Vec<usize>) {
    if *element < 6 {
        pairs(plan, element, members);
    }
}

mod outcomes;

#[test]
fn closed_cycle_terminates_and_owner_hook_is_authoritative() {
    let slot = Slot::from_static(
        native_slot().with_element_owner_fn(Some(|_, &e| (e == 1).then_some(0))),
        0,
    );
    let selector = whole(slot);
    let mut initial = initial_plan();
    initial.routes.push(Vec::new());
    let mut d = director(initial.clone());
    let mut state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::new(1, 3, None).with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert_eq!(m.telemetry_label(), "runtime_list_chain");
    let undo = m.do_move(&mut d);
    assert!(d.working_solution().routes[0].contains(&1));
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
}

#[test]
fn fully_fixed_source_cannot_start_a_chain() {
    let slot = Slot::from_static(
        native_slot().with_element_owner_fn(Some(|_, &e| (e < 4).then_some(0))),
        0,
    );
    let selector = whole(slot);
    let mut initial = initial_plan();
    initial.routes.push(Vec::new());
    let d = director(initial);
    let mut state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::new(1, 3, None).with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert_eq!(m.telemetry_label(), "runtime_list_ruin");
}
#[test]
fn chain_bound_preserves_the_ordinary_seeded_stream() {
    let mut initial = initial_plan();
    initial.elements = (0..36).collect();
    initial.routes = (0..3).map(|i| (12 * i..12 * i + 12).collect()).collect();
    let mut d = director(initial.clone());
    let selector = whole(Slot::from_static(native_slot(), 0));
    let stream = |adaptive| {
        let mut state = selector.selector.new_stream_state();
        selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            MoveStreamContext::new(1, 3, None).with_adaptive_defaults(adaptive),
        )
    };
    let mut adaptive = stream(true);
    let mut ordinary = stream(false);
    let m = adaptive.next_owned_candidate(d.working_solution()).unwrap();
    assert_eq!(m.telemetry_label(), "runtime_list_chain");
    let mut full = crate::heuristic::r#move::list_kernel::RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut full);
    assert_eq!(full.record.scores, 64);
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
    while let Some(expected) = ordinary.next_owned_candidate(d.working_solution()) {
        let actual = adaptive.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(
            actual.candidate_trace_identity(),
            expected.candidate_trace_identity()
        );
    }
    assert!(adaptive
        .next_owned_candidate(d.working_solution())
        .is_none());
}
#[test]
fn last_relocation_takes_spilled_sources_without_invalidating_earlier_draws() {
    use super::super::emission::RuntimeListEmitter;
    use crate::heuristic::r#move::list_kernel::MemberCoordinates;
    use crate::heuristic::selector::list_kernel::{GroupChangeCursor, GroupSnapshot};
    use crate::list_placement::OwnerRestriction;

    let (providers, slots) = Slot::collect(vec![grouped_slot(pairs)]);
    let members: MemberCoordinates = (0..6).map(|pos| (0, pos)).collect();
    assert!(members.spilled());
    let original = members.as_ptr();
    let mut cursor = GroupChangeCursor::<ListPlan, _>::new(
        RuntimeListEmitter::new(slots[0].bind(&providers), false),
        vec![GroupSnapshot {
            members,
            restriction: OwnerRestriction::Unrestricted,
        }],
        vec![6, 2],
        MoveStreamContext::default(),
        Some(0),
        0,
    );
    let retained = cursor.pull(&mut ()).unwrap();
    let middle = cursor.pull(&mut ()).unwrap();
    let last = cursor.pull(&mut ()).unwrap();
    assert!(cursor.pull(&mut ()).is_none());
    for (offset, candidate) in [retained, middle, last].iter().enumerate() {
        let RuntimeListRecipe::GroupChange { coordinates, .. } = candidate.recipe() else {
            panic!("expected a group relocation");
        };
        assert_eq!(coordinates.sources.as_ptr() == original, offset == 2);
        assert!(coordinates
            .sources
            .iter()
            .copied()
            .eq((0..6).map(|i| (0, i))));
        assert!(coordinates
            .destination_positions
            .iter()
            .copied()
            .eq(offset..offset + 6));
    }
}

mod branch_budget;
mod cancellation;
#[path = "groups/deeper.rs"]
mod deeper;
mod owners;
mod plateau;
mod random;
