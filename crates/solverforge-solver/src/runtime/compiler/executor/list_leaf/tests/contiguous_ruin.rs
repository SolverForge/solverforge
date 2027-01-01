//! Contiguous list ruin: adjacent segments from the seed's list and from the
//! list holding the position nearest to the seed.

use std::num::NonZeroU8;

use solverforge_config::{ListRuinMoveSelectorConfig, ListRuinSourceStrategy, MoveSelectorConfig};

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};

use super::super::super::super::graph::ListLeafKind;
use super::super::spec::RuntimeListRecipe;
use super::support::SelectorFixture;
use super::support::{director, initial_plan, native_slot, ListPlan, Slot};

type Selector = SelectorFixture;

fn contiguous(ruin_count: usize, max_source_routes: Option<u8>, slot: Slot) -> Selector {
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
        min_ruin_count: ruin_count,
        max_ruin_count: ruin_count,
        moves_per_step: Some(40),
        source_strategy: ListRuinSourceStrategy::Contiguous,
        max_source_routes: max_source_routes.and_then(NonZeroU8::new),
        ..ListRuinMoveSelectorConfig::default()
    });
    SelectorFixture::new(ListLeafKind::Ruin, &config, vec![slot], Some(11))
}

/// Applies and undoes every candidate the selector emits, checking each
/// against `check(sources, routes_after_recreate)`.
fn exercise(
    selector: &Selector,
    mut check: impl FnMut(&[(usize, Vec<usize>)], &[Vec<usize>]),
) -> usize {
    let mut score_director = director(initial_plan());
    let initial = score_director.working_solution().routes.clone();
    let initial_score = score_director.calculate_score();
    let mut stream_state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut stream_state,
        &selector.providers,
        &score_director,
        MoveStreamContext::default(),
    );
    let mut count = 0;
    while let Some(candidate) = cursor.next_owned_candidate(score_director.working_solution()) {
        let RuntimeListRecipe::Ruin { sources, .. } = candidate.recipe() else {
            panic!("an ungrouped slot ruins through plain ruin recipes");
        };
        let sources: Vec<(usize, Vec<usize>)> = sources
            .iter()
            .map(|(entity, indices)| (entity, indices.to_vec()))
            .collect();
        for (_, indices) in &sources {
            assert!(
                indices.windows(2).all(|pair| pair[1] == pair[0] + 1),
                "segment {indices:?} is not contiguous"
            );
        }
        assert!(candidate.is_doable(&score_director));
        let undo = candidate.do_move(&mut score_director);
        let mut elements: Vec<usize> = score_director
            .working_solution()
            .routes
            .iter()
            .flatten()
            .copied()
            .collect();
        elements.sort_unstable();
        assert_eq!(elements, (0..8).collect::<Vec<_>>(), "every stop once");
        check(&sources, &score_director.working_solution().routes);
        candidate.undo_move(&mut score_director, undo);
        assert_eq!(score_director.working_solution().routes, initial);
        assert_eq!(score_director.calculate_score(), initial_score);
        count += 1;
    }
    count
}

#[test]
fn removes_a_segment_on_the_seed_route_and_around_its_nearest_stop() {
    // Routes [0 1 2 3] and [4 5 6 7]; the nearest stop to (route, p) on the
    // other route is position p, so the two segments share a position.
    let count = exercise(
        &contiguous(4, None, Slot::from_static(native_slot(), 0)),
        |sources, _| {
            assert_eq!(sources.len(), 2, "{sources:?}");
            assert_ne!(sources[0].0, sources[1].0);
            assert_eq!(
                sources
                    .iter()
                    .map(|(_, indices)| indices.len())
                    .sum::<usize>(),
                4
            );
            assert!(
                sources[0]
                    .1
                    .iter()
                    .any(|index| sources[1].1.contains(index)),
                "{sources:?} does not start at the seed's nearest stop"
            );
        },
    );
    assert_eq!(count, 40);
}

#[test]
fn one_source_route_keeps_the_segment_on_the_seed_route() {
    let count = exercise(
        &contiguous(3, Some(1), Slot::from_static(native_slot(), 0)),
        |sources, _| {
            assert_eq!(sources.len(), 1, "{sources:?}");
            assert_eq!(sources[0].1.len(), 3);
        },
    );
    assert_eq!(count, 40);
}

/// Stop 2 has no legal owner; odd stops stay on their current route.
fn restricted_owner(_: &ListPlan, element: &usize) -> Option<usize> {
    match element {
        2 => Some(usize::MAX),
        odd if odd % 2 == 1 => Some(odd / 4),
        _ => None,
    }
}

#[test]
fn segments_stop_at_ineligible_stops_and_recreate_keeps_owner_restrictions() {
    let slot = Slot::from_static(
        native_slot().with_element_owner_fn(Some(restricted_owner)),
        0,
    );
    let initial = initial_plan().routes;
    let count = exercise(&contiguous(4, None, slot), |sources, routes| {
        for (entity, indices) in sources {
            assert!(
                indices.iter().all(|&index| initial[*entity][index] != 2),
                "{sources:?} removed or crossed the ineligible stop"
            );
        }
        for (route, stops) in routes.iter().enumerate() {
            for &stop in stops {
                if stop % 2 == 1 {
                    assert_eq!(route, stop / 4, "stop {stop} left its fixed route");
                }
            }
        }
    });
    assert_eq!(count, 40);
}

/// Stops 0 and 1 form a group that leaves and returns together.
fn first_pair(_: &ListPlan, element: &usize, members: &mut Vec<usize>) {
    if *element < 2 {
        members.extend([0, 1]);
    }
}

#[test]
fn grouped_slots_ruin_whole_groups_across_both_segments() {
    let selector = contiguous(
        3,
        None,
        Slot::from_static(native_slot().with_element_group_fn(Some(first_pair)), 0),
    );
    let mut score_director = director(initial_plan());
    let initial = score_director.working_solution().routes.clone();
    let mut stream_state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut stream_state,
        &selector.providers,
        &score_director,
        MoveStreamContext::default(),
    );
    let mut pair_ruins = 0;
    while let Some(candidate) = cursor.next_owned_candidate(score_director.working_solution()) {
        let RuntimeListRecipe::GroupRuin { plan, .. } = candidate.recipe() else {
            panic!("a grouped slot ruins through grouped plans");
        };
        let ruined: Vec<usize> = plan
            .removed
            .iter()
            .map(|&(entity, position)| initial[entity][position])
            .collect();
        assert!(ruined.iter().any(|&stop| stop < 4) && ruined.iter().any(|&stop| stop >= 4));
        if ruined.contains(&0) || ruined.contains(&1) {
            pair_ruins += 1;
            assert!(ruined.contains(&0) && ruined.contains(&1), "{ruined:?}");
        }
        assert!(candidate.is_doable(&score_director));
        let undo = candidate.do_move(&mut score_director);
        candidate.undo_move(&mut score_director, undo);
        assert_eq!(score_director.working_solution().routes, initial);
    }
    assert!(pair_ruins > 0, "some ruin drew the pair");
}

/// One joint unit leaves regret no ordering choice. On tied scores the first
/// placement wins, and descent cannot improve it. Only the source becomes
/// empty, so skipping empty destinations isolates its exclusion in the control.
#[test]
fn contiguous_removal_can_refill_the_source_but_elimination_cannot() {
    use ListRuinSourceStrategy::{Contiguous, Random};

    let mut initial = initial_plan();
    initial.routes[0].truncate(2);
    initial.routes[1].splice(..0, [2, 3]);
    let mut d = director(initial);
    let score = d.calculate_score();
    for (strategy, skip_empty, eliminate, destination) in [
        (Contiguous, false, false, 0),
        (Contiguous, true, false, 1),
        (Random, false, true, 1),
    ] {
        let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
            min_ruin_count: 2,
            max_ruin_count: 2,
            moves_per_step: Some(1),
            max_source_list_len: Some(2),
            skip_empty_destinations: skip_empty,
            max_source_routes: if eliminate { None } else { NonZeroU8::new(1) },
            source_strategy: strategy,
            ..ListRuinMoveSelectorConfig::default()
        });
        let slot = Slot::from_static(native_slot().with_element_group_fn(Some(first_pair)), 0);
        let selector = SelectorFixture::new(ListLeafKind::Ruin, &config, vec![slot], Some(11));
        let mut stream = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut stream,
            &selector.providers,
            &d,
            MoveStreamContext::default().with_adaptive_defaults(eliminate),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        let RuntimeListRecipe::GroupRuin { plan, .. } = m.recipe() else {
            panic!("both selectors must use joint reinsertion");
        };
        assert_eq!(plan.removed.as_slice(), &[(0, 0), (0, 1)]);
        assert_eq!(plan.unit_ends.as_slice(), &[2]);
        assert_eq!(plan.eliminate, eliminate);
        assert_eq!(plan.skip_empty_destinations, skip_empty);
        assert!(!plan.chain && !plan.regional && !plan.widen);
        assert!(m.is_doable(&d));
        let undo = m.do_move(&mut d);
        assert_eq!(
            &m.placements(&undo).unwrap()[..],
            &[(destination, 0, 0), (destination, 1, 1)]
        );
        let routes = &d.working_solution().routes;
        assert_eq!(routes[0].is_empty(), destination == 1);
        assert_eq!(&routes[destination][..2], &[0, 1]);
        assert!(routes.iter().flatten().copied().eq(0..8));
        assert_eq!(d.calculate_score(), score);
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes[0], [0, 1]);
        assert_eq!(d.working_solution().routes[1], [2, 3, 4, 5, 6, 7]);
        assert_eq!(d.calculate_score(), score);
    }
}

#[test]
fn plain_ruin_stops_in_owner_validation_before_the_next_member() {
    use crate::heuristic::r#move::list_kernel::RepairBudget;
    use std::cell::Cell;
    thread_local! { static READS: Cell<usize> = const { Cell::new(0) }; }
    let slot = native_slot().with_element_owner_fn(Some(|_, _| {
        READS.set(READS.get() + 1);
        None
    }));
    let fixture = contiguous(4, Some(1), Slot::from_static(slot, 0));
    let d = director(initial_plan());
    let mut cursor = fixture.selector.open_cursor_with_stream_state(
        &mut fixture.selector.new_stream_state(),
        &fixture.providers,
        &d,
        MoveStreamContext::default(),
    );
    let candidate = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert!(matches!(candidate.recipe(), RuntimeListRecipe::Ruin { .. }));
    READS.set(0);
    let stop = || READS.get() == 2;
    let mut budget = RepairBudget::new(&stop, None);
    assert!(!candidate.check_legality(&d, &mut budget));
    assert!(budget.interrupted);
    assert_eq!(READS.get(), 2);
    assert_eq!((budget.record.edits, budget.record.scores), (0, 0));
    READS.set(0);
    assert!(candidate.is_doable(&d));
    assert_eq!(READS.get(), 4);
    assert_eq!(d.working_solution().routes, initial_plan().routes);
}
