use super::{GroupRuinPlan, PlanningSolution, RuinUndo};
use crate::heuristic::r#move::list_kernel::{
    group_ruin_undo_move, replay_placements, RepairBudget, StaticListRuinAccess,
};
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

#[derive(Clone, Debug)]
struct Plan {
    routes: [Vec<usize>; 3],
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

#[test]
fn regional_cancel_after_rejected_return_keeps_the_accepted_directed_score() {
    let access = StaticListRuinAccess {
        entity_count: |_: &Plan| 3,
        list_len: |s, i| s.routes[i].len(),
        list_get: |s, i, p| s.routes[i].get(p).copied(),
        list_remove: |s, i, p| s.routes[i].remove(p),
        list_insert: |s, i, p, v| s.routes[i].insert(p, v),
        element_owner_fn: None,
        precedence_element_count: None,
        precedence_index_to_element: None,
        precedence_successors_fn: None,
        variable_name: "routes",
        descriptor_index: 0,
        list_field: None,
    };
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "directed travel"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.routes.as_slice()) as fn(&Plan) -> &[Vec<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, _: &Vec<usize>| true,
        |row: &Vec<usize>| {
            SoftScore::of(
                row.windows(2)
                    .map(|edge| match edge {
                        [3, 1] | [1, 0] | [0, 4] => 1,
                        _ => 10,
                    })
                    .sum(),
            )
        },
        false,
    );
    let plan = GroupRuinPlan {
        removed: [(0, 1), (1, 0), (2, 0)].into_iter().collect(),
        unit_ends: (1..=3).collect(),
        bounds: Default::default(),
        regional: true,
        eliminate: false,
        widen: true,
        chain: false,
        skip_empty_destinations: false,
    };
    let mut d = ScoreDirector::new(
        Plan {
            routes: [vec![3, 0, 1, 4], vec![], vec![2]],
            score: None,
        },
        (penalty,),
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-30));
    let mut steps: RuinUndo = [(0, 1, 0), (0, 2, 1), (2, 0, 2)].into_iter().collect();
    // Score the seed, swap 0 and 1, reject the reverse swap, then deny
    // scoring the transfer across the fixed left boundary after it was applied.
    let mut budget = RepairBudget::new(&|| false, Some(3));
    let mut values = [None; 3];
    super::super::super::improve(
        &access,
        &[0, 1, 2],
        &plan,
        &mut d,
        &mut budget,
        &mut values,
        &mut steps,
    );
    assert!(budget.interrupted);
    assert_eq!((budget.record.scores, budget.record.edits), (3, 3));
    assert_eq!(values, [None; 3]);
    assert_eq!(steps.as_slice(), &[(0, 1, 0), (0, 1, 1), (2, 0, 2)]);
    let expected = [vec![3, 1, 0, 4], vec![], vec![2]];
    assert_eq!(d.working_solution().routes, expected);
    assert_eq!(d.working_solution().score(), Some(SoftScore::of(-3)));
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
    group_ruin_undo_move(&access, &plan, &steps, &mut d);
    assert_eq!(
        d.working_solution().routes,
        [vec![3, 0, 4], vec![1], vec![2]]
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-11));
    replay_placements(&access, &plan.removed, &plan.unit_ends, &steps, &mut d);
    assert_eq!(d.working_solution().routes, expected);
    assert_eq!(d.calculate_score(), SoftScore::of(-3));

    // Ordinary descent must also discard the score of its rejected swap.
    let ordinary = GroupRuinPlan {
        regional: false,
        ..plan
    };
    let mut budget = RepairBudget::new(&|| false, Some(2));
    super::super::super::improve(
        &access,
        &[0, 1, 2],
        &ordinary,
        &mut d,
        &mut budget,
        &mut values,
        &mut steps,
    );
    assert!(budget.interrupted);
    assert_eq!(budget.record.scores, 2);
    assert_eq!(d.working_solution().routes, expected);
    assert_eq!(d.working_solution().score(), Some(SoftScore::of(-3)));
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
}
