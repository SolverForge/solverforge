//! Nearby recreate: a list ruin of a slot with a distance meter trials only
//! the ruined lists and the lists nearest the removed elements.

use solverforge_config::{ListRuinMoveSelectorConfig, MoveSelectorConfig};

use crate::heuristic::r#move::list_kernel::RecreateDestinations;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};

use super::super::super::super::graph::ListLeafKind;
use super::super::spec::RuntimeListRecipe;
use super::support::SelectorFixture;
use super::support::{director, initial_plan, native_slot, ListPlan, Slot};

mod regional;
mod repartition;

type Selector = SelectorFixture;

fn ruin_selector(min: usize, max: usize, slot: Slot) -> Selector {
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
        min_ruin_count: min,
        max_ruin_count: max,
        moves_per_step: Some(60),
        ..ListRuinMoveSelectorConfig::default()
    });
    SelectorFixture::new(ListLeafKind::Ruin, &config, vec![slot], Some(5))
}

/// Twelve lists of two stops each and two empty lists. The position metric
/// ranks lists by index distance, so list `r`'s nearest lists are `r - 1`
/// and `r + 1`, then `r - 2` and `r + 2`, and so on.
fn fleet() -> ListPlan {
    let mut plan = initial_plan();
    plan.elements = (0..24).collect();
    plan.routes = (0..12)
        .map(|route| vec![route * 2, route * 2 + 1])
        .collect();
    plan.routes.extend([Vec::new(), Vec::new()]);
    plan
}

/// Emits every candidate of one step, applies, checks and undoes it.
fn exercise(
    selector: &Selector,
    mut check: impl FnMut(&RecreateDestinations, usize, &ListPlan, &ListPlan),
) -> usize {
    let mut score_director = director(fleet());
    let initial = score_director.working_solution().clone();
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
        let RuntimeListRecipe::Ruin {
            sources,
            destinations,
            ..
        } = candidate.recipe()
        else {
            panic!("an ungrouped slot ruins through plain ruin recipes");
        };
        let source = sources.iter().next().expect("one source list").0;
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
        assert_eq!(elements, (0..24).collect::<Vec<_>>(), "every stop once");
        check(
            destinations,
            source,
            &initial,
            score_director.working_solution(),
        );
        candidate.undo_move(&mut score_director, undo);
        assert_eq!(score_director.working_solution().routes, initial.routes);
        assert_eq!(score_director.calculate_score(), initial_score);
        count += 1;
    }
    count
}

#[test]
fn ruin_lists_the_source_and_its_nearest_lists() {
    let count = exercise(
        &ruin_selector(1, 2, Slot::from_static(native_slot(), 0)),
        |destinations, source, _, _| {
            // Seven nearest lists by index distance, ties to the lower list.
            let mut expected = vec![source];
            let mut step = 1;
            while expected.len() < 8 {
                for owner in [source.checked_sub(step), Some(source + step)] {
                    if let Some(owner) = owner.filter(|&owner| owner < 12) {
                        if expected.len() < 8 {
                            expected.push(owner);
                        }
                    }
                }
                step += 1;
            }
            assert_eq!(*destinations, RecreateDestinations::nearby(expected));
        },
    );
    assert_eq!(count, 60);
}

#[test]
fn recreate_places_only_on_listed_lists_and_the_first_empty_list() {
    let count = exercise(
        &ruin_selector(1, 2, Slot::from_static(native_slot(), 0)),
        |destinations, _, before, after| {
            let listed: Vec<usize> = destinations.owners().expect("nearby recreate").collect();
            for owner in 0..after.routes.len() {
                if !listed.contains(&owner) && owner != 12 {
                    assert_eq!(after.routes[owner], before.routes[owner], "list {owner}");
                }
            }
        },
    );
    assert_eq!(count, 60);
}

#[test]
fn owner_restricted_lists_recreate_on_every_owner() {
    fn any_owner(_: &ListPlan, _: &usize) -> Option<usize> {
        None
    }
    let slot = Slot::from_static(native_slot().with_element_owner_fn(Some(any_owner)), 0);
    let count = exercise(&ruin_selector(1, 2, slot), |destinations, _, _, _| {
        assert_eq!(*destinations, RecreateDestinations::ALL);
    });
    assert_eq!(count, 60);
}
#[test]
fn winner_survives_scratch_reuse_and_replay_skips_placement_search() {
    use std::cell::Cell;
    thread_local! { static SEARCH: Cell<bool> = const { Cell::new(true) }; }
    let slot = native_slot().with_element_owner_fn(Some(|_, _| {
        assert!(SEARCH.get(), "placement search during replay");
        None
    }));
    let long_routes = || {
        let mut plan = fleet();
        plan.routes = vec![(0..12).collect(), (12..24).collect(), vec![]];
        plan
    };
    let selector = ruin_selector(10, 10, Slot::from_static(slot, 0));
    let mut state = selector.selector.new_stream_state();
    let mut d = director(long_routes());
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::default(),
    );
    let first = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let mut budget = crate::heuristic::r#move::list_kernel::RepairBudget::new(&|| false, None);
    let undo = first.trial(&mut d, &mut budget);
    let steps = first.placements(&undo).unwrap();
    assert!(steps.spilled());
    let storage = steps.as_ptr();
    assert!(budget.record.placements.is_none());
    let expected = d.working_solution().routes.clone();
    assert_ne!(expected, long_routes().routes);
    let expected_score = d.calculate_score();
    first.undo_trial(&mut d, undo, &mut budget.record.placements);
    let placements = budget.record.placements.unwrap();
    assert_eq!(placements.as_ptr(), storage);
    assert_eq!(d.working_solution().routes, long_routes().routes);
    let mut later = 0;
    while let Some(other) = cursor.next_owned_candidate(d.working_solution()) {
        let undo = other.do_move(&mut d);
        other.undo_move(&mut d, undo);
        later += 1;
    }
    assert_eq!(later, 59);
    SEARCH.set(false);
    for replica in [&mut d, &mut director(long_routes())] {
        first.replay(&placements, replica);
        assert_eq!(replica.working_solution().routes, expected);
        assert_eq!(replica.calculate_score(), expected_score);
        assert_eq!(
            director(replica.working_solution().clone()).calculate_score(),
            expected_score
        );
    }
    SEARCH.set(true);
}
#[test]
fn native_sweep_advances_the_same_stop_once_per_gap() {
    use crate::heuristic::r#move::list_kernel::RepairBudget;
    use std::cell::Cell;
    thread_local! { static GAP: Cell<usize> = const { Cell::new(0) }; }
    let mut slot = native_slot();
    slot.list_reverse = |plan, owner, start, end| {
        assert_eq!((owner, start, end), (0, GAP.get(), GAP.get() + 2));
        plan.routes[owner][start..end].reverse();
        GAP.set(start + 1);
    };
    let selector = ruin_selector(1, 1, Slot::from_static(slot, 0));
    let mut state = selector.selector.new_stream_state();
    let mut plan = initial_plan();
    plan.routes = vec![(0..8).collect()];
    let mut d = director(plan);
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::default(),
    );
    let candidate = cursor.next_owned_candidate(d.working_solution()).unwrap();
    for limit in 0..=8 {
        GAP.set(0);
        let mut budget = RepairBudget::new(&|| false, Some(limit));
        let undo = candidate.trial(&mut d, &mut budget);
        assert_eq!(GAP.get(), limit.min(7) as usize);
        assert_eq!(budget.record.scores, limit);
        assert_eq!(budget.record.edits, limit + 2);
        assert_eq!(budget.interrupted, limit < 8);
        if limit == 8 {
            assert_eq!(
                candidate.placements(&undo).unwrap().as_slice(),
                &[(0, 0, 0)]
            );
        }
        candidate.undo_trial(&mut d, undo, &mut budget.record.placements);
        assert!(d.working_solution().routes[0].iter().copied().eq(0..8));
    }
}

#[test]
fn interrupted_spilled_removals_restore_original_positions() {
    use crate::heuristic::r#move::list_kernel::RepairBudget;
    use std::cell::Cell;
    let selector = ruin_selector(12, 12, Slot::from_static(native_slot(), 0));
    let mut state = selector.selector.new_stream_state();
    let mut plan = fleet();
    plan.routes = vec![(0..24).collect()];
    let mut d = director(plan);
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::default(),
    );
    let candidate = cursor.next_owned_candidate(d.working_solution()).unwrap();
    for cut in 1..=13 {
        let polls = Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            polls.get() == cut
        };
        let mut budget = RepairBudget::new(&stop, None);
        let undo = candidate.trial(&mut d, &mut budget);
        assert!(budget.interrupted);
        assert_eq!(budget.record.edits, cut - 1);
        assert_eq!(budget.record.scores, 0);
        assert!(candidate.left_solution_unchanged(&undo));
        assert!(d.working_solution().routes[0].iter().copied().eq(0..24));
    }
}

#[test]
fn cancel_mid_repair_is_atomic() {
    use crate::heuristic::r#move::list_kernel::RepairBudget;
    use std::cell::Cell;
    let selector = ruin_selector(2, 2, Slot::from_static(native_slot(), 0));
    let mut state = selector.selector.new_stream_state();
    let mut d = director(fleet());
    let baseline = d.calculate_score();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::default(),
    );
    let candidate = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let run = |limit, interrupt_at, d: &mut solverforge_scoring::ScoreDirector<ListPlan, ()>| {
        let polls = Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            polls.get() == interrupt_at
        };
        let mut budget = RepairBudget::new(&stop, limit);
        let undo = candidate.trial(d, &mut budget);
        if budget.interrupted {
            assert!(candidate.left_solution_unchanged(&undo));
        }
        candidate.undo_trial(d, undo, &mut budget.record.placements);
        assert_eq!(budget.record.placements.is_none(), budget.interrupted);
        assert_eq!(d.working_solution().routes, fleet().routes);
        assert_eq!(d.calculate_score(), baseline);
        (budget.interrupted, budget.record.scores, polls.get())
    };
    let (interrupted, scores, polls) = run(None, 0, &mut d);
    assert!(!interrupted && scores > 1);
    for limit in [0, 1, scores - 1, scores] {
        let (stopped, used, _) = run(Some(limit), 0, &mut d);
        assert_eq!(used, limit);
        assert_eq!(stopped, limit < scores);
    }
    for at in 1..=polls {
        assert!(run(None, at, &mut d).0, "missed poll {at}");
    }
}
