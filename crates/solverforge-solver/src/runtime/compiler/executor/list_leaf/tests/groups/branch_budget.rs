mod comparison;
mod redistribution;

use super::*;
use crate::heuristic::r#move::list_kernel::RepairBudget;
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

#[test]
fn a_long_terminal_cannot_exhaust_the_first_intermediate_placement() {
    for grouped in [false, true] {
        let mut initial = initial_plan();
        initial.elements = (0..84).collect();
        let (slot, expected) = if grouped {
            initial.routes = vec![vec![0, 1], vec![2, 3], (4..84).collect()];
            (grouped_slot(first_pair_only), vec![3, 0, 1])
        } else {
            initial.routes = vec![vec![0], vec![2, 3], (4..84).collect(), vec![1]];
            (Slot::from_static(native_slot(), 0), vec![3, 0])
        };
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "intermediate handoff"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, r: &Vec<usize>| r.contains(&0) && !r.starts_with(&[3, 0]),
            |_: &Vec<usize>| SoftScore::of(1),
            false,
        );
        let mut d = ScoreDirector::new(initial.clone(), (penalty,));
        assert_eq!(d.calculate_score(), SoftScore::of(-1));
        let selector = whole(slot);
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            MoveStreamContext::new(1, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        for limit in [1, 21, 22, 32, 33, 63, 64] {
            let mut budget = RepairBudget::new(&|| false, Some(limit));
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(budget.record.scores, limit);
            if limit < 64 {
                assert!(budget.interrupted && m.placements(&undo).unwrap().is_empty());
                assert_eq!(d.working_solution().routes, initial.routes);
            } else {
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                assert_eq!(d.working_solution().routes[1], expected);
                let mut replica = director(initial.clone());
                m.replay(m.placements(&undo).unwrap(), &mut replica);
                assert_eq!(
                    replica.working_solution().routes,
                    d.working_solution().routes
                );
            }
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-1));
        }
    }
}

#[test]
fn single_closure_branches_rotate_legal_terminals() {
    let mut initial = initial_plan();
    initial.elements = (0..67).collect();
    initial.routes = vec![vec![0], (1..65).collect(), vec![65], vec![66]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "last terminal"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, r: &Vec<usize>| r.contains(&1) && r.as_slice() != [1, 66],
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
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert_eq!(budget.record.scores, 64);
    assert_eq!(d.calculate_score(), SoftScore::of(0));
    assert_eq!(d.working_solution().routes[3], [1, 66]);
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

#[test]
fn full_owners_can_rotate_without_a_spare_slot() {
    for (count, step, trials) in [(3, 13, 8), (4, 17, 32)] {
        let mut initial = initial_plan();
        initial.routes = vec![vec![0, 1], vec![2, 3], vec![4, 5], vec![6, 7]];
        initial.routes.truncate(count);
        initial.elements.truncate(2 * count);
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "full routes"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, r: &Vec<usize>| {
                !matches!(r.as_slice(), [0, 5] | [2, 1] | [4, 3] | [6, 7])
            },
            |r: &Vec<usize>| SoftScore::of(if r.len() == 2 { 1 } else { 10 }),
            false,
        );
        let mut d = ScoreDirector::new(initial.clone(), (penalty,));
        assert_eq!(d.calculate_score(), SoftScore::of(-3));
        let selector = whole(Slot::from_static(native_slot(), 0));
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        // Both displacement orders have two choices per handoff, then a vacancy and any spare gaps.
        for limit in 0..=trials {
            let mut budget = RepairBudget::new(&|| false, Some(limit));
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(budget.record.scores, limit);
            if limit < trials {
                assert!(budget.interrupted && m.placements(&undo).unwrap().is_empty());
                assert_eq!(d.working_solution().routes, initial.routes);
            } else {
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                assert_eq!(
                    d.working_solution().routes,
                    [vec![0, 5], vec![2, 1], vec![4, 3], vec![6, 7]][..count]
                );
                let mut replica = director(initial.clone());
                m.replay(m.placements(&undo).unwrap(), &mut replica);
                assert_eq!(
                    replica.working_solution().routes,
                    d.working_solution().routes
                );
            }
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-3));
        }
    }
}

#[test]
fn a_single_remaining_trial_can_fill_an_interior_vacancy() {
    let mut initial = initial_plan();
    initial.elements = (0..256).collect();
    initial.routes = (0..4).map(|i| (64 * i..64 * i + 64).collect()).collect();
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "interior rotation"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, r: &Vec<usize>| {
            r.len() != 64 || !matches!((r[0], r[1]), (0, 129) | (64, 1) | (128, 65) | (192, 193))
        },
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let mut d = ScoreDirector::new(initial.clone(), (penalty,));
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
    let selector = whole(Slot::from_static(native_slot(), 0));
    let mut state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::new(17, 3, None).with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert_eq!(budget.record.scores, 64);
    assert_eq!(d.calculate_score(), SoftScore::of(0));
    let mut replica = director(initial.clone());
    m.replay(m.placements(&undo).unwrap(), &mut replica);
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
}

#[test]
fn widened_chain_ranks_each_handoff_and_charges_only_consumed_probes() {
    use crate::heuristic::selector::move_selector::SearchBias::{Broaden, Escape, Ordinary};
    use crate::stats::choice::{Ledger, Observe};
    struct Cut(Ledger, u128);
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.0.meter.probes >= self.1
        }
        fn ledger(&mut self) -> Option<&mut Ledger> {
            Some(&mut self.0)
        }
    }
    let mut initial = initial_plan();
    initial.routes = vec![vec![0, 1], vec![2, 3], vec![4, 5], vec![6, 7]];
    for slot in [
        Slot::from_static(native_slot(), 0),
        super::super::support::dynamic_slot_for(ListLeafKind::Ruin),
    ] {
        let selector = whole(slot);
        let d = director(initial.clone());
        for bias in [Ordinary, Broaden, Escape] {
            let mut context = MoveStreamContext::new(65, 3, None).with_adaptive_defaults(true);
            context.bias = bias;
            let mut state = selector.selector.new_stream_state();
            let mut cursor = selector.selector.open_cursor_with_stream_state(
                &mut state,
                &selector.providers,
                &d,
                context,
            );
            let mut work = Cut(Ledger::new(vec![], 1), u128::MAX);
            if bias != Ordinary {
                work.1 = 3;
                assert!(cursor.pull_move(d.working_solution(), &mut work).is_none());
                assert_eq!(work.0.meter.probes, 3);
                work.1 = u128::MAX;
                work.0.meter.probes = 0;
            }
            let m = cursor
                .pull_move(d.working_solution(), &mut work)
                .expect("chain after retry");
            let RuntimeListRecipe::GroupRuin { plan, .. } = m.into_recipe() else {
                panic!("expected a chain")
            };
            assert!(plan.chain);
            if bias == Ordinary {
                assert_eq!(&plan.removed[..], &[(0, 0), (2, 1), (3, 1)]);
                assert_eq!(work.0.meter.probes, 0);
            } else {
                assert_eq!(&plan.removed[..], &[(0, 0), (1, 0), (2, 0)]);
                assert_eq!(work.0.meter.probes, 10);
            }
            assert_eq!(d.working_solution().routes, initial.routes);
        }
    }
}

#[test]
fn widened_exchange_reinserts_both_stops_away_from_their_vacancies() {
    use crate::heuristic::selector::move_selector::SearchBias;
    let mut initial = initial_plan();
    initial.routes = vec![vec![0, 1, 2], vec![3, 4, 5], vec![6, 7]];
    for slot in [
        Slot::from_static(native_slot(), 0),
        super::super::support::dynamic_slot_for(ListLeafKind::Ruin),
    ] {
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "directed exchange"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, r: &Vec<usize>| !matches!(r.as_slice(), [1, 2, 3] | [4, 0, 5] | [6, 7]),
            |_: &Vec<usize>| SoftScore::of(1),
            false,
        );
        let mut d = ScoreDirector::new(initial.clone(), (penalty,));
        assert_eq!(d.calculate_score(), SoftScore::of(-2));
        let selector = whole(slot);
        let mut state = selector.selector.new_stream_state();
        let mut context = MoveStreamContext::new(1, 3, None).with_adaptive_defaults(true);
        context.bias = SearchBias::Escape;
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            context,
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        // Three outbound gaps times three spare gaps and three return gaps,
        // excluding the one ordinary swap.
        for limit in 0..=17 {
            let mut budget = RepairBudget::new(&|| false, Some(limit));
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(budget.record.scores, limit);
            if limit < 17 {
                assert!(budget.interrupted && m.placements(&undo).unwrap().is_empty());
                assert_eq!(d.working_solution().routes, initial.routes);
            } else {
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                assert_eq!(
                    d.working_solution().routes,
                    [vec![1, 2, 3], vec![4, 0, 5], vec![6, 7]]
                );
                let mut replica = director(initial.clone());
                m.replay(m.placements(&undo).unwrap(), &mut replica);
                assert_eq!(
                    replica.working_solution().routes,
                    d.working_solution().routes
                );
            }
            m.undo_move(&mut d, undo);
            assert_eq!(d.working_solution().routes, initial.routes);
            assert_eq!(d.calculate_score(), SoftScore::of(-2));
        }
    }
}

#[test]
fn every_four_owner_cycle_and_gap_replays_after_sibling_backtracking() {
    // The odd stop stays on each route. Independently choose the first and
    // last displaced owners; the remaining owner must be the middle link.
    let routes = || (0..4).map(|i| vec![2 * i, 2 * i + 1]).collect();
    let selector = whole(Slot::from_static(native_slot(), 0));
    for first in 1usize..4 {
        for last in (1..4).filter(|&i| i != first) {
            let middle = (1..4).find(|&i| i != first && i != last).unwrap();
            for gaps in 0..8 {
                let mut target = [[2 * last, 1]; 4];
                for (from, to) in [(0, first), (first, middle), (middle, last)] {
                    target[to] = [2 * from, 2 * to + 1];
                    if gaps & (1 << (to - 1)) != 0 {
                        target[to].reverse();
                    }
                }
                let mut initial = initial_plan();
                initial.routes = routes();
                let penalty = IncrementalUniConstraint::new(
                    ConstraintRef::new("", "cycle"),
                    ImpactType::Penalty,
                    source(
                        (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                        ChangeSource::Descriptor(0),
                    ),
                    move |_: &ListPlan, row: &Vec<usize>| !target.iter().any(|r| row == r),
                    |_: &Vec<usize>| SoftScore::of(1),
                    false,
                );
                let mut d = ScoreDirector::new(initial, (penalty,));
                assert_eq!(d.calculate_score(), SoftScore::of(-4));
                let mut state = selector.selector.new_stream_state();
                let mut cursor = selector.selector.open_cursor_with_stream_state(
                    &mut state,
                    &selector.providers,
                    &d,
                    MoveStreamContext::new(33, 3, None).with_adaptive_defaults(true),
                );
                let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
                assert_eq!(m.telemetry_label(), "runtime_list_chain");
                let mut budget = RepairBudget::new(&|| false, None);
                let undo = m.trial(&mut d, &mut budget);
                assert_eq!(budget.record.scores, 48);
                assert_eq!(d.working_solution().routes, target);
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                let mut other = initial_plan();
                other.routes = routes();
                let mut replica = director(other);
                m.replay(m.placements(&undo).unwrap(), &mut replica);
                assert_eq!(replica.working_solution().routes, target);
                m.undo_move(&mut d, undo);
                assert_eq!(d.working_solution().routes, routes());
                assert_eq!(d.calculate_score(), SoftScore::of(-4));
            }
        }
    }
}
