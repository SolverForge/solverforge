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
