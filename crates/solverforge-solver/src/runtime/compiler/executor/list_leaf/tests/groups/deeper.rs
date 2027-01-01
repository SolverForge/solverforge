use super::*;
use crate::heuristic::r#move::list_kernel::RepairBudget;
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

#[test]
fn third_displacement_beats_every_two_link_closure() {
    let mut initial = initial_plan();
    initial.elements.push(8);
    initial.routes = vec![vec![0, 1], vec![2, 3, 6], vec![4, 5, 7], vec![8]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "ordered handoff"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, row: &Vec<usize>| {
            !matches!(row.as_slice(), [] | [6, 0, 1] | [7, 2, 3] | [8, 4, 5])
        },
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let mut d = ScoreDirector::new(initial.clone(), (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-4));
    let selector = whole(grouped_slot(three_pairs));
    for step in [1, 17] {
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        let mut budget = RepairBudget::new(&|| false, None);
        let undo = m.trial(&mut d, &mut budget);
        if step == 1 {
            assert!(d.calculate_score() < SoftScore::of(0));
        } else {
            assert_eq!(d.calculate_score(), SoftScore::of(0));
            assert_eq!(
                d.working_solution().routes,
                [vec![], vec![6, 0, 1], vec![7, 2, 3], vec![8, 4, 5]]
            );
            // The original 36 closures run first; the reverse order uses the balance.
            assert_eq!(budget.record.scores, 64);
            let mut replica = director(initial.clone());
            m.replay(m.placements(&undo).unwrap(), &mut replica);
            assert_eq!(
                replica.working_solution().routes,
                d.working_solution().routes
            );
        }
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial.routes);
        assert_eq!(d.calculate_score(), SoftScore::of(-4));
        for limit in 0..budget.record.scores {
            let mut cut = RepairBudget::new(&|| false, Some(limit));
            let undo = m.trial(&mut d, &mut cut);
            assert!(cut.interrupted && m.placements(&undo).unwrap().is_empty());
            assert_eq!(cut.record.scores, limit);
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-4));
        }
    }
}
#[test]
fn fourth_link_closes_on_the_only_unused_owner() {
    let mut initial = initial_plan();
    initial.elements.truncate(5);
    initial.routes = (0..5).map(|i| vec![i]).collect();
    let mut d = director(initial.clone());
    let selector = whole(Slot::from_static(native_slot(), 0));
    let mut state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::new(41, 3, None).with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert!(m.is_doable(&d));
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    // Two open placements and one rotation per order. Ties keep the first order.
    assert_eq!(budget.record.scores, 18);
    assert_eq!(
        d.working_solution().routes,
        [vec![], vec![0], vec![1], vec![2], vec![3, 4]]
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
}
use super::super::super::cursor::groups::elimination_source;
use crate::heuristic::selector::move_selector::SearchBias::Focus;
#[test]
fn elimination_needs_two_unpinned_occupied_owners() {
    let slot = Slot::from_static(native_slot(), 0);
    let slot = slot.access();
    let mut plan = initial_plan();
    plan.routes.push(vec![]);
    let start = MoveStreamContext::default().with_adaptive_defaults(true);
    let mut next = MoveStreamContext::new(2, 0, None).with_adaptive_defaults(true);
    for pinned in [0, 1] {
        assert_eq!(
            elimination_source(&slot, &plan, |e| e == pinned, start, 5, None, &mut ()).unwrap(),
            None
        );
    }
    assert_eq!(
        elimination_source(&slot, &plan, |_| false, start, 3, None, &mut ()).unwrap(),
        None
    );
    assert_eq!(
        elimination_source(&slot, &plan, |_| false, next, 5, None, &mut ()).unwrap(),
        Some((1, 4, false))
    );
    next.bias = Focus(0, 0);
    assert_eq!(
        elimination_source(&slot, &plan, |_| false, next, 5, None, &mut ()).unwrap(),
        Some((0, 4, false))
    );
}
#[test]
fn each_edit_cut_restores_chain_and_elimination_without_a_score_cut() {
    use super::super::super::move_access::MoveAccessRef;
    use crate::heuristic::r#move::list_kernel::{group_ruin_trial, group_ruin_undo_move, Control};

    struct Cut {
        left: u64,
        stopped: bool,
        scores: u64,
    }
    impl Control for Cut {
        fn poll(&mut self) -> bool {
            !self.stopped
        }
        fn edit(&mut self) -> bool {
            self.stopped |= self.left == 0;
            if self.stopped {
                return false;
            }
            self.left -= 1;
            true
        }
        fn score(&mut self) -> bool {
            assert!(!self.stopped);
            self.scores += 1;
            true
        }
    }
    for step in [0, 1, 17] {
        let mut initial = initial_plan();
        initial.elements.push(8);
        initial.routes = vec![vec![0, 1], vec![2, 3, 6], vec![4, 5, 7], vec![8]];
        let mut d = director(initial.clone());
        let selector = whole(grouped_slot(three_pairs));
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        let mut full = RepairBudget::new(&|| false, None);
        let undo = m.trial(&mut d, &mut full);
        let expected = d.working_solution().routes.clone();
        assert_ne!(expected, initial.routes);
        m.undo_move(&mut d, undo);
        let RuntimeListRecipe::GroupRuin { access, plan } = m.into_recipe() else {
            panic!("expected a static group repair")
        };
        let MoveAccessRef::Static(access) = access.view() else {
            panic!("expected static hooks")
        };
        assert_eq!(plan.chain, step != 0);
        assert_eq!(plan.eliminate, step == 0);
        assert!(full.record.edits > full.record.scores);
        for left in 0..=full.record.edits {
            let mut cut = Cut {
                left,
                stopped: false,
                scores: 0,
            };
            let undo = group_ruin_trial(
                access,
                &plan,
                plan.sorted_owners().as_slice(),
                &mut d,
                &mut cut,
            );
            assert_eq!(cut.left, 0);
            if left < full.record.edits {
                assert!(cut.stopped && undo.is_empty());
                assert_eq!(d.working_solution().routes, initial.routes);
            } else {
                assert!(!cut.stopped);
                assert_eq!(cut.scores, full.record.scores);
                assert_eq!(d.working_solution().routes, expected);
            }
            group_ruin_undo_move(access, &plan, &undo, &mut d);
            assert_eq!(d.working_solution().routes, initial.routes);
        }
    }
}

#[test]
fn oversized_group_does_not_hide_a_movable_singleton() {
    let mut initial = initial_plan();
    initial.routes = vec![vec![0, 1, 2, 3, 4, 5], vec![6], vec![7]];
    let selector = whole(grouped_slot(|_, element, members| {
        if *element < 5 {
            members.extend(0..5);
        }
    }));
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
    assert!(m.is_doable(&d));
    let undo = m.do_move(&mut d);
    let routes = &d.working_solution().routes;
    assert_eq!(routes[0], [0, 1, 2, 3, 4]);
    assert_eq!(routes[1], [5]);
    assert!(routes[2].contains(&6) && routes[2].contains(&7));
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
}

#[test]
fn mixed_owners_offer_only_complete_movable_chain_units() {
    for grouped in [false, true] {
        let mut initial = initial_plan();
        initial.routes = vec![vec![0, 1, 6], vec![2, 3, 7], vec![4, 5]];
        let mut slot = native_slot().with_element_owner_fn(Some(|_, &value| match value {
            1 => Some(0),
            3 => Some(1),
            _ => None,
        }));
        if grouped {
            slot = slot.with_element_group_fn(Some(three_pairs));
        }
        let selector = whole(Slot::from_static(slot, 0));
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
        assert!(m.is_doable(&d));
        let mut budget = RepairBudget::new(&|| false, None);
        let undo = m.trial(&mut d, &mut budget);
        assert!(!budget.interrupted && budget.record.scores > 0);
        let routes = &d.working_solution().routes;
        let (first, second) = if grouped { (6, 7) } else { (0, 2) };
        assert!(routes[0].contains(&1) && routes[1].contains(&3));
        assert!(routes[1].contains(&first) && routes[2].contains(&second));
        if grouped {
            assert_pairs_together(routes, 3);
        }
        let mut replica = director(initial.clone());
        m.replay(m.placements(&undo).unwrap(), &mut replica);
        assert_eq!(&replica.working_solution().routes, routes);
        m.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial.routes);
    }
}

#[test]
fn destinations_compete_in_either_order_when_their_combined_gaps_exceed_budget() {
    for (split, long_first) in [(2, false), (2, true), (301, false), (301, true)] {
        for target in [split - 1, 602 - split] {
            let mut initial = initial_plan();
            initial.elements = (0..602).collect();
            initial.routes = vec![vec![0], (1..split).collect(), (split..602).collect()];
            if long_first {
                initial.routes.swap(1, 2);
            }
            let penalty = IncrementalUniConstraint::new(
                ConstraintRef::new("", "last delivery"),
                ImpactType::Penalty,
                source(
                    (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                    ChangeSource::Descriptor(0),
                ),
                move |_: &ListPlan, row: &Vec<usize>| {
                    row.contains(&0) && (row.len() != target + 1 || row.last() != Some(&0))
                },
                |_: &Vec<usize>| SoftScore::of(1),
                false,
            );
            let mut d = ScoreDirector::new(initial.clone(), (penalty,));
            assert_eq!(d.calculate_score(), SoftScore::of(-1));
            let selector = whole(Slot::from_static(native_slot(), 0));
            let mut state = selector.selector.new_stream_state();
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut state,
                &selector.providers,
                &d,
                MoveStreamContext::default().with_adaptive_defaults(true),
            );
            let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
            assert_eq!(m.telemetry_label(), "runtime_list_eliminate");
            let mut budget = RepairBudget::new(&|| false, None);
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(budget.record.scores, 512);
            assert_eq!(d.calculate_score(), SoftScore::of(0));
            let mut replica = director(initial.clone());
            m.replay(m.placements(&undo).unwrap(), &mut replica);
            assert_eq!(
                replica.working_solution().routes,
                d.working_solution().routes
            );
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-1));
        }
    }
}

#[test]
fn long_terminal_does_not_hide_later_closures_or_change_tie_order() {
    for tie in [false, true] {
        let mut initial = initial_plan();
        initial.elements = (0..83).collect();
        initial.routes = vec![vec![0], vec![1], (2..82).collect(), vec![82]];
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "transfer destination"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            move |_: &ListPlan, row: &Vec<usize>| {
                row.contains(&1) && row.as_slice() != [82, 1] && !(tie && row.starts_with(&[2, 1]))
            },
            |_: &Vec<usize>| SoftScore::of(1),
            false,
        );
        let mut d = ScoreDirector::new(initial.clone(), (penalty,));
        assert_eq!(d.calculate_score(), SoftScore::of(-1));
        let selector = whole(Slot::from_static(native_slot(), 0));
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            MoveStreamContext::new(1, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        let mut expected = initial.routes.clone();
        expected[0].clear();
        expected[1][0] = 0;
        expected[if tie { 2 } else { 3 }].insert(1, 1);
        for limit in [1, 2, 3, 4, 63, 64] {
            let mut budget = RepairBudget::new(&|| false, Some(limit));
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(budget.record.scores, limit);
            if limit < 64 {
                assert!(budget.interrupted && m.placements(&undo).unwrap().is_empty());
                assert_eq!(d.working_solution().routes, initial.routes);
            } else {
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                assert_eq!(d.working_solution().routes, expected);
                let mut replica = director(initial.clone());
                m.replay(m.placements(&undo).unwrap(), &mut replica);
                assert_eq!(replica.working_solution().routes, expected);
            }
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-1));
        }
    }
}

#[test]
fn two_link_rounds_reach_every_ordered_owner_pair() {
    for count in 3..=7 {
        let mut initial = initial_plan();
        initial.elements = (0..count).collect();
        initial.routes = (0..count).map(|i| vec![i]).collect();
        let mut d = director(initial.clone());
        let selector = whole(Slot::from_static(native_slot(), 0));
        for source in 0..count {
            let mut seen = vec![false; count];
            // Sample the two-link depth once per depth cycle for this source.
            for round in 0..count - 1 {
                let step = 1 + 4 * (source + 3 * round * count);
                let mut state = selector.selector.new_stream_state();
                let mut cursor = selector.selector.open_cursor_with_stream_state(
                    &mut state,
                    &selector.providers,
                    &d,
                    MoveStreamContext::new(step as u64, 3, None).with_adaptive_defaults(true),
                );
                let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
                assert_eq!(m.telemetry_label(), "runtime_list_chain");
                let mut budget = RepairBudget::new(&|| false, None);
                let undo = m.trial(&mut d, &mut budget);
                let routes = &d.working_solution().routes;
                assert!(routes[source].is_empty());
                let receiver = routes
                    .iter()
                    .position(|r| r.as_slice() == [source])
                    .unwrap();
                assert!(
                    !seen[receiver],
                    "repeated {source} -> {receiver} with {count} owners"
                );
                seen[receiver] = true;
                assert_eq!(budget.record.scores, 2 * (count - 2) as u64);
                let mut replica = director(initial.clone());
                m.replay(m.placements(&undo).unwrap(), &mut replica);
                assert_eq!(&replica.working_solution().routes, routes);
                m.undo_move(&mut d, undo);
                assert_eq!(d.working_solution().routes, initial.routes);
            }
            assert!(seen
                .iter()
                .enumerate()
                .all(|(i, &hit)| hit == (i != source)));
        }
    }
}

#[test]
fn displacement_positions_do_not_advance_in_lockstep() {
    let selector = whole(Slot::from_static(native_slot(), 0));
    for (a, b) in [(2, 2), (3, 3), (3, 4), (4, 2)] {
        let mut initial = initial_plan();
        initial.elements = (0..a + b + 1).collect();
        initial.routes = vec![(0..a).collect(), (a..a + b).collect(), vec![a + b]];
        let d = director(initial);
        let mut seen = vec![false; a * b];
        // Same source, displacement owner and depth after each full rotation.
        for epoch in 0..a * b {
            let step = 1 + 4 * 3 * 3 * 2 * epoch as u64;
            let mut state = selector.selector.new_stream_state();
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut state,
                &selector.providers,
                &d,
                MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
            );
            let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
            let RuntimeListRecipe::GroupRuin { plan, .. } = m.into_recipe() else {
                panic!("expected a chain")
            };
            assert!(plan.chain);
            let path = plan.removed;
            let &[(0, from), (1, displaced)] = path.as_slice() else {
                panic!("{path:?}")
            };
            assert!(!seen[from * b + displaced], "{a}x{b} repeated {path:?}");
            seen[from * b + displaced] = true;
        }
        assert!(seen.into_iter().all(|hit| hit));
    }
}
