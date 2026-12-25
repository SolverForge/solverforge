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
        let mut state = selector.new_stream_state();
        let mut cursor = selector.open_cursor_with_stream_state(
            &mut state,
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
            assert_eq!(budget.record.scores, 27);
            let mut replica = director(initial.clone());
            m.replay(budget.record.placements.as_ref().unwrap(), &mut replica);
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
            assert!(cut.interrupted && cut.record.placements.is_none());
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
    let mut state = selector.new_stream_state();
    let mut cursor = selector.open_cursor_with_stream_state(
        &mut state,
        &d,
        MoveStreamContext::new(41, 3, None).with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    assert!(m.is_doable(&d));
    let mut budget = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut budget);
    assert_eq!(budget.record.scores, 2);
    assert_eq!(
        d.working_solution().routes,
        [vec![], vec![0], vec![1], vec![2], vec![3, 4]]
    );
    m.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial.routes);
}
use super::super::super::cursor::groups::elimination_source;
use crate::heuristic::selector::move_selector::SearchBias::{Focus, Ordinary};
#[test]
fn elimination_needs_two_unpinned_occupied_owners() {
    let slot = Slot::from_static(native_slot(), 0);
    let mut plan = initial_plan();
    plan.routes.push(vec![]);
    for pinned in [0, 1] {
        assert_eq!(
            elimination_source(&slot, &plan, |e| e == pinned, 0, 5, Ordinary),
            None
        );
    }
    assert_eq!(
        elimination_source(&slot, &plan, |_| false, 0, 3, Ordinary),
        None
    );
    assert_eq!(
        elimination_source(&slot, &plan, |_| false, 2, 5, Ordinary),
        Some((1, 4, false))
    );
    assert_eq!(
        elimination_source(&slot, &plan, |_| false, 2, 5, Focus(0, 0)),
        Some((0, 4, false))
    );
}
