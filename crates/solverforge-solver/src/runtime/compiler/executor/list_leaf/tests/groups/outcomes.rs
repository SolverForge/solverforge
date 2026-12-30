//! Make each possible closure the sole optimum in turn.
use super::*;
use crate::heuristic::r#move::list_kernel::RepairBudget;
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

fn start() -> ListPlan {
    let mut plan = initial_plan();
    plan.routes = vec![vec![0, 1], vec![2, 3, 6], vec![4, 5, 7]];
    plan
}

fn closures() -> Vec<([usize; 3], [usize; 5])> {
    // All ways to merge each ordered pair with the untouched members.
    let mut legal = Vec::new();
    for i in 0..2 {
        for j in i + 1..3 {
            for k in 0..4 {
                for l in k + 1..5 {
                    let mut b = vec![6];
                    b.insert(i, 0);
                    b.insert(j, 1);
                    let mut c = vec![4, 5, 7];
                    c.insert(k, 2);
                    c.insert(l, 3);
                    legal.push((b.try_into().unwrap(), c.try_into().unwrap()));
                }
            }
        }
    }
    legal
}

#[test]
fn two_hop_chain_unlocks_feasible_transfer_for_every_legal_closure() {
    let legal = closures();
    assert_eq!(legal.len(), 30);
    for &(middle, terminal) in &legal {
        let scored = || {
            let penalty = IncrementalUniConstraint::new(
                ConstraintRef::new("", "terminal loads"),
                ImpactType::Penalty,
                source(
                    (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                    ChangeSource::Descriptor(0),
                ),
                move |_: &ListPlan, row: &Vec<usize>| {
                    !row.is_empty() && *row != middle && *row != terminal
                },
                |_: &Vec<usize>| SoftScore::of(1),
                false,
            );
            ScoreDirector::new(start(), (penalty,))
        };
        let mut d = scored();
        assert_eq!(d.calculate_score(), SoftScore::of(-3));
        let selector = whole(grouped_slot(three_pairs));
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
        let mut full = RepairBudget::new(&|| false, None);
        let undo = m.trial(&mut d, &mut full);
        assert_eq!(full.record.scores as usize, legal.len());
        assert_eq!(d.calculate_score(), SoftScore::of(0));
        let routes = &d.working_solution().routes;
        assert!(routes[0].is_empty());
        assert_eq!(routes[1], middle);
        assert_eq!(routes[2], terminal);
        assert_pairs_together(routes, 3);
        let mut replica = scored();
        assert_eq!(replica.calculate_score(), SoftScore::of(-3));
        m.undo_trial(&mut d, undo, &mut full.record.placements);
        m.replay(full.record.placements.as_ref().unwrap(), &mut replica);
        let replayed = &replica.working_solution().routes;
        assert!(replayed[0].is_empty());
        assert_eq!(replayed[1], middle);
        assert_eq!(replayed[2], terminal);
        assert_eq!(replica.calculate_score(), SoftScore::of(0));
        assert_eq!(d.calculate_score(), SoftScore::of(-3));
        assert_eq!(d.working_solution().routes, start().routes);
    }
}

#[test]
fn pending_group_cannot_escape_and_interruption_at_depth_restores() {
    let occupied = IncrementalUniConstraint::new(
        ConstraintRef::new("", "occupied owners"),
        ImpactType::Penalty,
        source(
            (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &ListPlan, row: &Vec<usize>| !row.is_empty(),
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let mut d = ScoreDirector::new(start(), (occupied,));
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
    let selector = whole(grouped_slot(three_pairs));
    let mut state = selector.selector.new_stream_state();
    let mut cursor = selector.selector.open_cursor_with_stream_state(
        &mut state,
        &selector.providers,
        &d,
        MoveStreamContext::new(1, 3, None).with_adaptive_defaults(true),
    );
    let m = cursor.next_owned_candidate(d.working_solution()).unwrap();
    let mut full = RepairBudget::new(&|| false, None);
    let undo = m.trial(&mut d, &mut full);
    assert_eq!(
        d.working_solution().routes,
        [vec![], vec![0, 1, 6], vec![2, 3, 4, 5, 7]]
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-2));
    m.undo_move(&mut d, undo);
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
    assert_eq!(d.working_solution().routes, start().routes);
    for limit in 0..full.record.scores {
        let mut budget = RepairBudget::new(&|| false, Some(limit));
        let discarded = m.trial(&mut d, &mut budget);
        assert!(budget.interrupted && m.left_solution_unchanged(&discarded));
        assert_eq!(budget.record.scores, limit);
        m.undo_trial(&mut d, discarded, &mut budget.record.placements);
        assert!(budget.record.placements.is_none());
        assert_eq!(d.calculate_score(), SoftScore::of(-3));
        assert_eq!(d.working_solution().routes, start().routes);
    }
}
