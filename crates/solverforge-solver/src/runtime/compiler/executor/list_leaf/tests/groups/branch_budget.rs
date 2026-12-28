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
        let mut state = selector.new_stream_state();
        let mut cursor = selector.open_cursor_with_stream_state(
            &mut state,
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
                assert!(budget.interrupted && budget.record.placements.is_none());
                assert_eq!(d.working_solution().routes, initial.routes);
            } else {
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                assert_eq!(d.working_solution().routes[1], expected);
                let mut replica = director(initial.clone());
                m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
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
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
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
    m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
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
    for (count, step, trials) in [(3, 13, 4), (4, 17, 16)] {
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
        let mut state = selector.new_stream_state();
        let mut cursor = selector.open_cursor_with_stream_state(
            &mut state,
            &d,
            MoveStreamContext::new(step, 3, None).with_adaptive_defaults(true),
        );
        let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        // Two insertion choices at each handoff, one vacancy and three more gaps if a spare exists.
        for limit in 0..=trials {
            let mut budget = RepairBudget::new(&|| false, Some(limit));
            let undo = m.trial(&mut d, &mut budget);
            assert_eq!(budget.record.scores, limit);
            if limit < trials {
                assert!(budget.interrupted && budget.record.placements.is_none());
                assert_eq!(d.working_solution().routes, initial.routes);
            } else {
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                assert_eq!(
                    d.working_solution().routes,
                    [vec![0, 5], vec![2, 1], vec![4, 3], vec![6, 7]][..count]
                );
                let mut replica = director(initial.clone());
                m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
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
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::new(17, 3, None).with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert_eq!(budget.record.scores, 64);
    assert_eq!(d.calculate_score(), SoftScore::of(0));
    let mut replica = director(initial.clone());
    m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
}
