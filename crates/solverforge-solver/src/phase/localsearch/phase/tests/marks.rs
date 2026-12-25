use crate::heuristic::r#move::compound_scalar::{CompoundScalarEdit, CompoundScalarMove};
use crate::heuristic::selector::move_selector::MoveCandidateRef;
use crate::phase::localsearch::evaluation::{run_trial, TrialOutcome};
use solverforge_core::{domain::PlanningSolution, score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{Director, IncrementalUniConstraint, ScoreDirector};

#[derive(Clone, Debug)]
struct Allocation {
    rows: [Option<usize>; 3],
    score: Option<SoftScore>,
}
impl PlanningSolution for Allocation {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}
fn director() -> impl Director<Allocation> {
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "Load"),
        ImpactType::Penalty,
        source(
            (|p: &Allocation| p.rows.as_slice()) as fn(&Allocation) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Allocation, _: &Option<usize>| true,
        |v: &Option<usize>| SoftScore::of(v.unwrap() as i64),
        false,
    );
    ScoreDirector::new(
        Allocation {
            rows: [Some(1); 3],
            score: None,
        },
        (penalty,),
    )
}
fn change(start: usize, value: usize) -> CompoundScalarMove<Allocation> {
    CompoundScalarMove::new(
        "replace",
        (start..start + 2)
            .map(|row| {
                CompoundScalarEdit::static_edit(
                    0,
                    row,
                    0,
                    "line",
                    Some(value),
                    |p: &Allocation, i, _| p.rows[i],
                    |p, i, _, v| p.rows[i] = v,
                    None,
                )
            })
            .collect(),
    )
}
#[test]
fn uninitialized_score_restores() {
    let mut d = director();
    for _ in 0..2 {
        let outcome = run_trial(
            &MoveCandidateRef::Borrowed(&change(0, 2)),
            &mut d,
            SoftScore::of(-3),
        );
        assert!(matches!(outcome,TrialOutcome::Scored(s) if s==SoftScore::of(-5)));
        assert_eq!(d.working_solution().rows, [Some(1); 3]);
        assert!(!d.snapshot_score_state().initialized);
        assert_eq!(d.working_solution().score, None);
    }
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
}
#[test]
fn nested_failure_restores_parent_not_root() {
    use crate::heuristic::r#move::composite::with_preview;
    let mut d = director();
    d.calculate_score();
    let root = d.snapshot_score_state();
    let result = with_preview(&mut d, root, &change(0, 2), |d, _| {
        assert_eq!(d.calculate_score(), SoftScore::of(-5));
        for value in [4, 7] {
            let parent = d.snapshot_score_state();
            let failed: Result<(), usize> = with_preview(d, parent, &change(1, value), |d, _| {
                assert_eq!(d.calculate_score(), SoftScore::of(-2 - 2 * value as i64));
                Err(value)
            });
            assert_eq!(failed, Err(value));
            assert_eq!(d.working_solution().rows, [Some(2), Some(2), Some(1)]);
            assert_eq!(d.calculate_score(), SoftScore::of(-5));
        }
        None::<()>
    });
    assert!(result.is_none());
    assert_eq!(d.working_solution().rows, [Some(1); 3]);
    assert_eq!(d.calculate_score(), SoftScore::of(-3));
    assert!(
        matches!(run_trial(&MoveCandidateRef::Borrowed(&change(1,3)),&mut d,SoftScore::of(-3)),TrialOutcome::Scored(s) if s==SoftScore::of(-7))
    );
}
#[test]
fn cancel_at_each_edit_restores_exactly() {
    use crate::heuristic::r#move::SequentialCompositeMoveRef;
    use crate::phase::localsearch::evaluation::controlled_trial;
    let left = change(0, 2);
    let right = change(1, 4);
    let pair = MoveCandidateRef::Sequential(SequentialCompositeMoveRef::from_parts(
        &left,
        &right,
        0,
        &[0, 1, 2],
        "pair",
        None,
        false,
    ));
    let mut d = director();
    let baseline = d.calculate_score();
    for boundary in 1..=6 {
        let polls = std::cell::Cell::new(0);
        let outcome = controlled_trial(&pair, &mut d, baseline, &|| {
            polls.set(polls.get() + 1);
            polls.get() == boundary
        });
        if boundary <= 5 {
            assert!(
                matches!(outcome, TrialOutcome::Interrupted { .. }),
                "boundary {boundary}"
            );
            assert_eq!(outcome.calculated_score(), boundary >= 4);
        } else {
            assert!(matches!(outcome,TrialOutcome::Scored(s) if s==SoftScore::of(-10)));
        }
        assert_eq!(d.working_solution().rows, [Some(1); 3]);
        assert_eq!(d.snapshot_score_state().committed_score, Some(baseline));
        assert_eq!(d.calculate_score(), SoftScore::of(-3));
        let next = run_trial(&MoveCandidateRef::Borrowed(&right), &mut d, baseline);
        assert!(matches!(next,TrialOutcome::Scored(s) if s==SoftScore::of(-9)));
    }
}
#[test]
fn last_score_spent_inside_right_child_rolls_back_both_edits() {
    use crate::heuristic::r#move::{
        list_kernel::{Control, RepairBudget},
        Move, SequentialCompositeMoveRef,
    };
    use crate::phase::localsearch::evaluation::recorded_trial;
    let left = change(0, 2);
    let right = change(1, 4);
    let pair = MoveCandidateRef::Sequential(SequentialCompositeMoveRef::from_parts(
        &left,
        &right,
        0,
        &[0, 1, 2],
        "pair",
        None,
        false,
    ));
    let mut d = director();
    let baseline = d.calculate_score();
    for limit in [1, 2] {
        let mut budget = RepairBudget::new(&|| false, Some(limit));
        let outcome = recorded_trial(
            &pair,
            &mut d,
            baseline,
            |m, d, b| {
                let undo = m.do_move(d);
                assert!(b.score());
                assert_eq!(d.calculate_score(), SoftScore::of(-10));
                undo
            },
            &mut budget,
        );
        assert_eq!(budget.record.scores, 1);
        assert_eq!(budget.interrupted, limit == 1);
        assert_eq!(outcome.calculated_score(), limit == 2);
        assert_eq!(d.working_solution().rows, [Some(1); 3]);
        assert_eq!(d.snapshot_score_state().committed_score, Some(baseline));
        assert_eq!(d.calculate_score(), baseline);
    }
}
