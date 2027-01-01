use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::realtime::problem_change::ClosureProblemChange;
use crate::scope::{SolverScope, WeightModeControl};
use crate::stats::choice::Ledger;
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::{score::SoftScore, ConstraintRef, ConstraintWeights, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{
    Director, IncrementalUniConstraint, ScoreDirector, UnweightedMode, WeightedMode,
};
use std::any::TypeId;

#[derive(Clone, Debug)]
struct Plan {
    rows: [bool; 2],
    weights: ConstraintWeights,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    const HAS_CONSTRAINT_WEIGHTS: bool = true;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }

    fn constraint_weights(&self) -> Option<&ConstraintWeights> {
        Some(&self.weights)
    }
}

fn weights(left: u32, right: u32) -> ConstraintWeights {
    let mut weights = ConstraintWeights::new();
    weights.set("left", left);
    weights.set("right", right);
    weights
}

#[test]
fn equal_score_weight_switches_rebuild_penalized_rows() {
    let penalty = |name: &'static str, side: bool| {
        IncrementalUniConstraint::new(
            ConstraintRef::new("", name),
            ImpactType::Penalty,
            source(
                (|p: &Plan| p.rows.as_slice()) as fn(&Plan) -> &[bool],
                ChangeSource::Descriptor(0),
            ),
            move |_: &Plan, row: &bool| *row == side,
            |_: &bool| SoftScore::of(1),
            false,
        )
    };
    let director = ScoreDirector::<Plan, _, _, WeightedMode>::with_descriptor_in_mode(
        Plan {
            rows: [false, true],
            weights: weights(2, 0),
            score: None,
        },
        (penalty("left", false), penalty("right", true)),
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |p, _| p.rows.len(),
    );
    let mut scope = SolverScope::new(director);
    scope.set_weight_mode_control(WeightModeControl::Switchable { weighted: true });
    scope.start_solving();
    assert_eq!(scope.calculate_score(), SoftScore::of(-2));
    let mut ledger = Ledger::new(vec![vec![0, 0]], 4);
    let generation = |g| {
        MoveStreamContext::new(0, 7, None)
            .at_generation(g)
            .committed_generation
            .unwrap()
    };
    let old = generation(scope.working_solution_generation());
    let index = &mut ledger.penalties;
    index.refresh(old, 0, |d, subset, rows| {
        scope.score_director().penalized_rows(d, subset, rows)
    });
    let active = index.active(0).unwrap();
    assert_eq!(active.len(), 1);
    assert!(active.contains(&0));
    assert_eq!(index.refresh(old, 0, |_, _, _| unreachable!()), 0);

    // Keep the index across both switches. Neither the rows nor the score
    // distinguish the two guided openings, and the intervening step is unguided.
    let change = |weights| {
        Box::new(ClosureProblemChange::<Plan, _>::new("reweight", move |d| {
            d.working_solution_mut().weights = weights;
        }))
    };
    let update = change(weights(1, 1));
    assert_eq!(scope.apply_problem_changes(vec![update]).unwrap(), None);
    let mut scope = scope.switch_score_director(|d| d.into_weight_mode::<UnweightedMode>());
    assert_eq!(scope.current_score(), Some(&SoftScore::of(-2)));
    let update = change(weights(0, 2));
    assert_eq!(scope.apply_problem_changes(vec![update]).unwrap(), None);
    let scope = scope.switch_score_director(|d| d.into_weight_mode::<WeightedMode>());
    assert_eq!(scope.current_score(), Some(&SoftScore::of(-2)));
    let new = generation(scope.working_solution_generation());
    assert_eq!(new.get(), old.get() + 2);
    let visits = index.refresh(new, 0, |d, subset, rows| {
        assert!(subset.is_none());
        scope.score_director().penalized_rows(d, subset, rows)
    });
    assert_eq!(visits, 2);
    let active = index.active(0).unwrap();
    assert_eq!(active.len(), 1);
    assert!(active.contains(&1));
}
