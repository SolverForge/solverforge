mod inner_score;
mod list;
mod weights;

use crate::builder::selector::types::SequentialMoveCarrier;
use crate::heuristic::r#move::{
    list_kernel::RepairBudget, Move, SequentialCompositeMove, SequentialCompositeMoveRef,
};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
use crate::phase::localsearch::evaluation::recorded_trial;
use crate::runtime::compiler::executor::local_search::RuntimeNeighborhoodMove;
type Carrier = RuntimeNeighborhoodMove<'static, Allocation, usize, Meter, Meter>;

use crate::heuristic::r#move::compound_scalar::{CompoundScalarEdit, CompoundScalarMove};
use crate::heuristic::selector::move_selector::MoveCandidateRef;
use crate::phase::localsearch::evaluation::{run_trial, TrialOutcome};
use solverforge_core::{domain::PlanningSolution, score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::api::constraint_set::IncrementalConstraint;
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
fn constraints(_: &Allocation) -> (impl IncrementalConstraint<Allocation, SoftScore>,) {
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
    (penalty,)
}
fn initial() -> Allocation {
    Allocation {
        rows: [Some(1); 3],
        score: None,
    }
}
fn director() -> impl Director<Allocation> {
    let plan = initial();
    let penalties = constraints(&plan);
    ScoreDirector::new(plan, penalties)
}
fn change(start: usize, value: usize) -> CompoundScalarMove<'static, Allocation> {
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
    use crate::heuristic::r#move::{list_kernel::Control, Move};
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
                if std::ptr::eq(m, &right) {
                    assert!(b.score());
                    assert_eq!(d.calculate_score(), SoftScore::of(-10));
                }
                undo
            },
            |m, d, u, _| m.undo_move(d, u),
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

#[test]
fn owned_subtrees_stop_between_leaves_and_restore_the_next_trial() {
    let join = |a, b| {
        Carrier::Sequential(SequentialCompositeMove::new(
            a,
            b,
            0,
            smallvec::smallvec![0, 1, 2],
            None,
        ))
    };
    let leaf = |i, v| Carrier::Grouped(change(i, v));
    let left = join(leaf(0, 2), join(leaf(1, 3), leaf(0, 4)));
    let right = join(join(leaf(1, 5), leaf(0, 6)), leaf(1, 7));
    let pair =
        SequentialCompositeMoveRef::from_parts(&left, &right, 0, &[0, 1, 2], "nested", None, false);
    check_interruptions(&pair, director(), |m| m);
}

#[test]
fn indexed_subtrees_stop_between_leaves_and_restore_the_next_trial() {
    use crate::builder::selector::types::{
        ComposedFlat, SelectorComposition, SelectorCompositionNode, SelectorCompositionState,
        StatefulComposedFlat,
    };
    use crate::heuristic::selector::move_selector::{
        ArenaMoveCursor, MoveStreamContext, ResourceMoveCursor, UnitResourceCursor,
    };
    use crate::phase::localsearch::MoveCursorSource;
    #[derive(Debug)]
    struct Change(usize, usize);
    impl ComposedFlat<Allocation, ()> for Change {
        fn new_stream_state(&self) {}
        fn validate_cursor<D: Director<Allocation>>(&self, _: &D) {}
    }
    impl<'a> StatefulComposedFlat<'a, Allocation, Carrier, (), ()> for Change {
        type Cursor = UnitResourceCursor<ArenaMoveCursor<Allocation, Carrier>>;
        fn size<D: Director<Allocation>>(&self, _: &(), _: &D) -> usize {
            1
        }
        fn open_cursor_with_stream_state<D: Director<Allocation>>(
            &'a self,
            _: &mut (),
            _: &mut (),
            _: &D,
            _: MoveStreamContext,
        ) -> Self::Cursor {
            let mut store = ArenaMoveCursor::new();
            store.push(Carrier::Grouped(change(self.0, self.1)));
            UnitResourceCursor::new(store)
        }
    }
    let mut graph = SelectorComposition::new();
    let [a, b, c, d, e, f] = [(0, 2), (1, 3), (0, 4), (1, 5), (0, 6), (1, 7)]
        .map(|(i, v)| graph.push(SelectorCompositionNode::Flat(Change(i, v))));
    let mut join = |left, right| {
        graph.push(SelectorCompositionNode::Cartesian {
            left,
            right,
            require_hard_improvement: false,
        })
    };
    let bc = join(b, c);
    let left = join(a, bc);
    let de = join(d, e);
    let right = join(de, f);
    join(left, right);
    let mut d = director();
    let mut state = SelectorCompositionState::<_, _, _, ()>::new(graph);
    let mut source = state.borrowed_source();
    let mut cursor = source.open_cursor(&mut (), &d, MoveStreamContext::default());
    let id = cursor
        .next_candidate_with_resources(&mut d, &mut ())
        .unwrap();
    let crate::builder::selector::types::CompositionView::Sequential(pair) =
        cursor.candidate(id).unwrap()
    else {
        panic!("expected a product")
    };
    check_interruptions(&pair, director(), |m| m.direct());
}

fn check_interruptions<
    D: Director<Allocation>,
    L: Move<Allocation, Undo = <Carrier as Move<Allocation>>::Undo>,
>(
    pair: &impl crate::phase::localsearch::evaluation::SequentialView<Allocation, D, Leaf = L>,
    mut d: D,
    raw: impl Fn(&L) -> &Carrier,
) {
    let baseline = d.calculate_score();
    for boundary in 1..=12 {
        let polls = std::cell::Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            polls.get() == boundary
        };
        let mut budget = RepairBudget::new(&stop, None);
        let outcome = crate::phase::localsearch::evaluation::sequential_trial(
            pair,
            &mut d,
            baseline,
            |m, d, _| m.is_doable_with_working_preview(d),
            |m, d, b| raw(m).trial(d, b),
            |m, d, u, r| raw(m).undo_trial(d, u, r),
            &mut budget,
        );
        assert_eq!(d.working_solution().rows, [Some(1); 3]);
        assert_eq!(d.snapshot_score_state().committed_score, Some(baseline));
        assert_eq!(d.calculate_score(), SoftScore::of(-3));
        if boundary <= 11 {
            assert!(
                matches!(outcome, TrialOutcome::Interrupted { .. }),
                "boundary {boundary}"
            );
            assert_eq!(
                outcome.calculated_score(),
                boundary >= 10,
                "boundary {boundary}"
            );
            assert_eq!(polls.get(), boundary);
        } else {
            assert!(matches!(outcome,TrialOutcome::Scored(s) if s==SoftScore::of(-20)));
        }
    }
}
