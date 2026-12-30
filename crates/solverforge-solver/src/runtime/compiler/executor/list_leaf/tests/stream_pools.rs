//! A list leaf's stream state keeps its kernels' candidate tables across
//! steps.

use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};

use super::super::super::super::graph::ListLeafKind;
use super::super::{RuntimeListNeighborhoodPlan, RuntimeListNeighborhoodSelector};
use super::support::{config, director, initial_plan, static_slot_for};

#[test]
fn closing_a_step_hands_the_candidate_tables_to_the_next() {
    let single = check_reuse(1);
    assert_eq!(check_reuse(2), 2 * single);
}

#[test]
fn immediate_pulls_do_not_register_ids_or_displace_retained_candidates() {
    let kind = ListLeafKind::Change;
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            kind,
            &config(kind),
            vec![static_slot_for(kind), static_slot_for(kind)],
            Some(7),
        )
        .unwrap(),
    );
    let d = director(initial_plan());
    let solution = d.working_solution();
    for context in [
        MoveStreamContext::default(),
        MoveStreamContext::new(5, 89, Some(64)),
    ] {
        let mut state = selector.new_stream_state();
        let mut cursor = selector.open_cursor_with_stream_state(&mut state, &d, context);
        let first = cursor.next_candidate(solution).unwrap();
        assert!(cursor.pull_move(solution, &mut ()).is_some());
        assert!(cursor
            .next_owned_candidate_matching(solution, |_| true)
            .is_some());
        let second = cursor.next_candidate(solution).unwrap();
        assert_eq!(second.index(), first.index() + 1);
        assert!(cursor.release_candidate(second));
        assert!(cursor.candidate(first).is_some());
        cursor.take_candidate(first);
        assert!(cursor.candidate(first).is_none());

        let mut state = selector.new_stream_state();
        let mut cursor = selector.open_cursor_with_stream_state(&mut state, &d, context);
        let count = std::iter::from_fn(|| cursor.pull_move(solution, &mut ())).count();
        assert!(count > 4);
        state.reclaim(&mut cursor);
        assert_eq!(state.pool_capacities().1, 0, "no slot union mappings");
    }
}

fn check_reuse(slots: usize) -> usize {
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Change,
            &config(ListLeafKind::Change),
            (0..slots)
                .map(|_| static_slot_for(ListLeafKind::Change))
                .collect(),
            Some(7),
        )
        .expect("test list plan compiles"),
    );
    let score_director = director(initial_plan());
    let mut stream_state = selector.new_stream_state();

    let mut cursor = selector.open_cursor_with_stream_state(
        &mut stream_state,
        &score_director,
        MoveStreamContext::default(),
    );
    let mut first = 0;
    while cursor
        .next_candidate(score_director.working_solution())
        .is_some()
    {
        first += 1;
    }
    assert!(first > 0, "list change emits candidates");
    stream_state.reclaim(&mut cursor);
    drop(cursor);
    let (slot_capacity, discovered_capacity) = stream_state.pool_capacities();
    assert!(
        slot_capacity >= first,
        "slot table kept {slot_capacity} of {first}"
    );
    if slots == 1 {
        assert_eq!(discovered_capacity, 0, "dense IDs need no union table");
    } else {
        assert!(discovered_capacity >= first / 2, "keep the mapped suffix");
    }

    let mut cursor = selector.open_cursor_with_stream_state(
        &mut stream_state,
        &score_director,
        MoveStreamContext::default(),
    );
    assert_eq!(
        stream_state.pool_capacities(),
        (0, 0),
        "an open cursor holds the tables"
    );
    let mut second = 0;
    while cursor
        .next_candidate(score_director.working_solution())
        .is_some()
    {
        second += 1;
    }
    assert_eq!(second, first, "a reused table yields the same stream");
    stream_state.reclaim(&mut cursor);
    assert_eq!(
        stream_state.pool_capacities(),
        (slot_capacity, discovered_capacity)
    );
    first
}
