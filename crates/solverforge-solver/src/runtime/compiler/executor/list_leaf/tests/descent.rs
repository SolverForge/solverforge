//! A greedy first insertion must move after the next insertion is scored.
use super::super::super::super::graph::ListLeafKind;
use super::super::{RuntimeListNeighborhoodPlan, RuntimeListNeighborhoodSelector};
use super::support::{initial_plan, native_slot, ListPlan, Slot};
use crate::heuristic::r#move::list_kernel::RepairBudget;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
use solverforge_config::{ListRuinMoveSelectorConfig, MoveSelectorConfig};
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

#[test]
fn repair_then_descent_crosses_valley_and_bounded_descent_replays_exactly() {
    let mut initial = initial_plan();
    initial.elements.truncate(4);
    initial.routes = vec![vec![0, 1], vec![2, 3]];
    let scored = || {
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "directed arrivals"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            |r: &Vec<usize>| {
                SoftScore::of(match r.as_slice() {
                    [] | [2, 3] | [0, 2, 3] | [1, 2, 0, 3] => 0,
                    [0, 1] => 1,
                    _ => 2,
                })
            },
            false,
        );
        ScoreDirector::new(initial.clone(), (penalty,))
    };
    let mut d = scored();
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
    let slot: Slot = Slot::from_static(native_slot(), 0);
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Ruin,
            &config,
            vec![slot],
            Some(7),
        )
        .unwrap(),
    );
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert_eq!(m.telemetry_label(), "runtime_list_eliminate");
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert_eq!(d.calculate_score(), SoftScore::of(0));
    assert_eq!(d.working_solution().routes, [vec![], vec![1, 2, 0, 3]]);
    let mut replica = scored();
    replica.calculate_score();
    m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
    assert_eq!(replica.calculate_score(), d.calculate_score());
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
    for limit in 0..budget.record.scores {
        let mut cap = RepairBudget::new(&|| false, Some(limit));
        let rejected = m.trial(&mut d, &mut cap);
        assert!(cap.interrupted && m.left_solution_unchanged(&rejected));
        assert_eq!(d.working_solution().routes, initial.routes);
        assert_eq!(d.calculate_score(), SoftScore::of(-1));
    }
}
#[test]
fn higher_regret_pair_precedes_singleton_and_replays_as_one_unit() {
    check_pair(|row| i64::from(row.contains(&1) && !row.starts_with(&[1, 2])));
}

#[test]
fn intact_pair_crosses_an_untouched_stop_in_either_direction() {
    for first in [[1, 2, 3, 4], [3, 4, 1, 2]] {
        check_pair(move |row| match row {
            [] | [3, 4] | [3, 1, 2, 4, 0] => 0,
            [0, 1, 2] => 1,
            r if r == first => 0,
            [a, b, c, d, 0] if [*a, *b, *c, *d] == first => 1,
            r if !r.contains(&1) => 2,
            _ => 10,
        });
    }
}

#[test]
fn later_singleton_cannot_split_a_recreated_adjacent_pair() {
    check_bounded_pair(std::num::NonZeroU8::new(1), |row| match row {
        [1, 0, 2, 3, 4] | [] | [3, 4] | [1, 2, 3, 4] => 0,
        [1, 2, 0, 3, 4] | [0, 1, 2] => 1,
        r if !r.contains(&1) => 2,
        _ => 10,
    });
}

fn check_pair(cost: impl Fn(&[usize]) -> i64 + Send + Sync + 'static) {
    check_bounded_pair(None, cost);
}

fn check_bounded_pair(
    max_member_distance: Option<std::num::NonZeroU8>,
    cost: impl Fn(&[usize]) -> i64 + Send + Sync + 'static,
) {
    let mut initial = initial_plan();
    initial.elements.truncate(5);
    initial.routes = vec![vec![0, 1, 2], vec![3, 4]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "pair before stops"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        move |row: &Vec<usize>| SoftScore::of(cost(row)),
        false,
    );
    let mut d = ScoreDirector::new(initial.clone(), (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
    let slot: Slot = Slot::from_static(
        native_slot().with_element_group_fn(Some(|_, e, out| {
            if e == 1 || e == 2 {
                out.extend([1, 2]);
            }
        })),
        0,
    );
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
        max_member_distance,
        ..Default::default()
    });
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Ruin,
            &config,
            vec![slot],
            Some(7),
        )
        .unwrap(),
    );
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    let placements = m.placements(&undo).unwrap();
    assert_eq!(
        placements.iter().map(|x| x.2).collect::<Vec<_>>(),
        [1, 2, 0]
    );
    if max_member_distance.is_some() {
        assert_eq!(d.working_solution().routes[1], [1, 2, 0, 3, 4]);
    }
    assert_eq!(
        d.calculate_score(),
        SoftScore::of(-i64::from(max_member_distance.is_some()))
    );
    let mut replica = super::support::director(initial.clone());
    m.replay(placements, &mut replica);
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
}
#[test]
fn many_occupied_routes_leave_budget_for_complete_redistribution() {
    let mut initial = initial_plan();
    initial.elements = (0..100).collect();
    initial.routes = (0..25).map(|i| (4 * i..4 * i + 4).collect()).collect();
    verify_redistribution(initial);
}

#[test]
fn oversized_destinations_leave_room_for_every_regret_round() {
    for count in [1, 2] {
        let mut initial = initial_plan();
        initial.elements = (0..5 + 200 * count).collect();
        initial.routes = vec![(0..5).collect()];
        initial
            .routes
            .extend((0..count).map(|i| (5 + 200 * i..205 + 200 * i).collect::<Vec<_>>()));
        verify_redistribution(initial);
    }
}

fn verify_redistribution(initial: ListPlan) {
    let mut d = super::support::director(initial.clone());
    let slot: Slot = Slot::from_static(native_slot(), 0);
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Ruin,
            &config,
            vec![slot],
            Some(7),
        )
        .unwrap(),
    );
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert!(!budget.incomplete);
    assert!(budget.record.scores <= 512);
    assert!(d.working_solution().routes[0].is_empty());
    let mut replica = super::support::director(initial.clone());
    m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
}

#[test]
fn local_allowance_restores_an_incomplete_repair_without_stopping_the_phase() {
    let mut initial = initial_plan();
    initial.elements = (0..205).collect();
    initial.routes = vec![(0..5).collect(), (5..205).collect()];
    let mut d = super::support::director(initial.clone());
    // A joint pair still requires the complete bounded placement search.
    let slot: Slot = Slot::from_static(
        native_slot().with_element_group_fn(Some(|_, e, out| {
            if e < 2 {
                out.extend([0, 1]);
            }
        })),
        0,
    );
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Ruin,
            &config,
            vec![slot],
            Some(7),
        )
        .unwrap(),
    );
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert!(m.left_solution_unchanged(&undo));
    assert!(!budget.interrupted);
    assert_eq!(budget.record.scores, 512);
    assert!(budget.incomplete);
    assert!(budget.record.placements.is_none());
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(
        cursor
            .next_owned_candidate(d.working_solution())
            .unwrap()
            .telemetry_label(),
        "runtime_list_group_ruin"
    );
}

#[test]
fn asymmetric_segment_cost_and_tight_windows_remain_feasible() {
    use std::cell::Cell;
    thread_local! { static EMPTY_READS:Cell<usize>=const {Cell::new(0)}; }
    let mut initial = initial_plan();
    initial.elements.truncate(4);
    initial.routes = vec![vec![0, 1], vec![2, 3], vec![]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "directed travel with deadlines"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, row: &Vec<usize>| !row.is_empty(),
        |r: &Vec<usize>| {
            let mut arrival = 0usize;
            let mut last = None;
            let mut late = 0;
            for &stop in r {
                arrival += if last.is_some_and(|p| p > stop) { 4 } else { 1 };
                late += arrival.saturating_sub(stop + 1);
                last = Some(stop);
            }
            SoftScore::of((10 + arrival + late * 100) as i64)
        },
        false,
    );
    let mut d = ScoreDirector::new(initial.clone(), (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-24));
    let slot: Slot = Slot::from_static(
        super::support::slot_with_lengths(|p, e| {
            if e == 2 {
                EMPTY_READS.set(EMPTY_READS.get() + 1);
            }
            p.routes[e].len()
        }),
        0,
    );
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Ruin,
            &config,
            vec![slot],
            Some(7),
        )
        .unwrap(),
    );
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    EMPTY_READS.set(0);
    let undo = m.do_move(&mut d);
    assert_eq!(EMPTY_READS.get(), 1, "no repeated scans of an empty owner");
    assert_eq!(
        d.working_solution().routes,
        [vec![], vec![0, 1, 2, 3], vec![]]
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-14));
    m.undo_move(&mut d, undo);
    assert_eq!(d.calculate_score(), SoftScore::of(-24));
}
#[test]
fn stagnation_moves_a_repaired_segment_to_an_untouched_destination() {
    use crate::heuristic::selector::move_selector::SearchBias;
    let mut initial = initial_plan();
    for end in [4, 70] {
        initial.elements = (0..end).collect();
        initial.routes = vec![vec![0, 1], vec![2], (3..end).collect()];
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "handoff"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            move |r: &Vec<usize>| {
                SoftScore::of(match r.as_slice() {
                    [] | [2] | [1, 0, 3] => 0,
                    r if r.iter().copied().eq(3..end) => 0,
                    r if end > 4 && r.iter().copied().eq((3..end).chain([1, 0])) => 0,
                    [0, 2] | [1, 2] | [1, 0, 2] => 1,
                    _ => 10,
                })
            },
            false,
        );
        let mut d = ScoreDirector::new(initial.clone(), (penalty,));
        assert_eq!(d.calculate_score(), SoftScore::of(-10));
        let slot = Slot::from_static(native_slot(), 0);
        let config =
            MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
        let selector = RuntimeListNeighborhoodSelector::new(
            RuntimeListNeighborhoodPlan::from_compiled(
                ListLeafKind::Ruin,
                &config,
                vec![slot],
                Some(7),
            )
            .unwrap(),
        );
        for (bias, target) in [
            (SearchBias::Focus(0, 0), -1),
            (SearchBias::Ordinary, -1),
            (SearchBias::Broaden, 0),
            (SearchBias::Escape, 0),
        ] {
            let mut context = MoveStreamContext::default().with_adaptive_defaults(true);
            context.bias = bias;
            let mut state = selector.new_stream_state();
            let mut cursor = selector.open_cursor_with_stream_state(&mut state, &d, context);
            let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
            let mut budget = RepairBudget::new(&|| false, None);
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(d.calculate_score(), SoftScore::of(target), "{bias:?}");
            if target == 0 {
                let expected = if end == 4 {
                    vec![1, 0, 3]
                } else {
                    (3..end).chain([1, 0]).collect()
                };
                assert_eq!(d.working_solution().routes, [vec![], vec![2], expected]);
            }
            let mut replica = super::support::director(initial.clone());
            m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
            assert_eq!(
                replica.working_solution().routes,
                d.working_solution().routes
            );
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-10));
        }
    }
}

#[test]
fn improved_boundary_can_exchange_with_an_earlier_settled_route() {
    let mut initial = initial_plan();
    initial.elements.truncate(5);
    initial.routes = vec![vec![0, 1, 2], vec![3], vec![4]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "ordered handoff"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, _: &Vec<usize>| true,
        |r: &Vec<usize>| {
            SoftScore::of(match r.as_slice() {
                // Regret places 0 first, then 1 and 2. Only relocating 1 unlocks
                // a profitable swap with the already settled 0 on another route.
                [] | [3] | [4] | [3, 0] | [0, 4, 2] => 0,
                [4, 1] => 1,
                [3, 1] => 2,
                [1, 4, 2] => 3,
                [4, 1, 2] => 5,
                _ => 20,
            })
        },
        false,
    );
    let mut d = ScoreDirector::new(initial.clone(), (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-20));
    let slot: Slot = Slot::from_static(native_slot(), 0);
    let config = MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default());
    let selector = RuntimeListNeighborhoodSelector::new(
        RuntimeListNeighborhoodPlan::from_compiled(
            ListLeafKind::Ruin,
            &config,
            vec![slot],
            Some(7),
        )
        .unwrap(),
    );
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::default().with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert_eq!(m.telemetry_label(), "runtime_list_eliminate");
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert_eq!(
        d.working_solution().routes,
        [vec![], vec![3, 1], vec![0, 4, 2]]
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-2));
    let mut replica = super::support::director(initial.clone());
    m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(d.calculate_score(), SoftScore::of(-20));
}
