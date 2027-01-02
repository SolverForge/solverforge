use super::{fixture, Plan};
use crate::heuristic::r#move::list_kernel::{
    group_ruin_trial, group_ruin_undo_move, Control, RepairBudget,
};
use smallvec::smallvec;
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

#[test]
fn pending_pair_survives_failed_first_rotation_and_reverse_cycle_replay() {
    let (mut access, mut plan) = fixture();
    plan.removed = smallvec![(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1)];
    plan.unit_ends = smallvec![2, 4, 6];
    let original = [vec![0, 1], vec![2, 3], vec![4, 5]];
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "reverse cycle"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.routes.as_slice()) as fn(&Plan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |p: &Plan, row: &Vec<usize>| {
            let owner = p.routes.iter().position(|r| std::ptr::eq(r, row)).unwrap();
            let first = [2, 4, 0][owner];
            row.as_slice() != [first, first + 1]
        },
        |_: &Vec<usize>| SoftScore::of(1),
        false,
    );
    let mut d = ScoreDirector::new(
        Plan {
            routes: original.clone(),
            score: None,
        },
        (penalty,),
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
    access.list_insert = |p, owner, pos, value| {
        if value == 0 && owner != 0 {
            assert!(p.routes.iter().all(Vec::is_empty));
        }
        p.routes[owner].insert(pos, value);
    };

    // Exercise the kernel directly with a blocked terminal, then let the
    // first order score and lose. Both must give the reverse order all pairs.
    for (blocked, edits, scores) in [(true, 9, 1), (false, 10, 2)] {
        access.element_owner_fn = if blocked {
            Some(|_, &value| (value == 5).then_some(1))
        } else {
            None
        };
        for limit in [edits - 1, edits] {
            let mut budget = RepairBudget::new(&|| false, Some(scores));
            let undo = budget.with_edits(limit, |control| {
                group_ruin_trial(&access, &plan, &[0, 1, 2], &mut d, control)
            });
            assert_eq!((budget.record.edits, budget.record.scores), (limit, scores));
            assert_eq!(budget.interrupted, limit < edits);
            if limit < edits {
                assert!(undo.is_empty());
            } else {
                assert_eq!(
                    d.working_solution().routes,
                    [vec![2, 3], vec![4, 5], vec![0, 1]]
                );
                assert_eq!(d.calculate_score(), SoftScore::of(0));
                group_ruin_undo_move(&access, &plan, &undo, &mut d);
            }
            assert_eq!(d.working_solution().routes, original);
            assert_eq!(d.calculate_score(), SoftScore::of(-3));
        }
    }
}
