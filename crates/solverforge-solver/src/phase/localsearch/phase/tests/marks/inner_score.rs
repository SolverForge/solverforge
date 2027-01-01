use super::*;
use crate::heuristic::r#move::{list_kernel::Control, Move};
use crate::heuristic::selector::move_selector::{
    ArenaMoveCursor, CandidateId, MoveCursor, MoveStreamContext, ResourceMoveCursor,
};
use crate::phase::localsearch::parallel::EvaluationPolicy;
use crate::phase::localsearch::{
    solve_local_search_with_resources, AcceptedCountForager, HillClimbingAcceptor, MoveCursorSource,
};
use crate::scope::SolverScope;
use solverforge_core::domain::SolutionDescriptor;
use std::any::TypeId;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

// Only this test's cursor writes the flag, including when running on a worker.
static CANCEL: AtomicBool = AtomicBool::new(false);
type Edit = CompoundScalarMove<'static, Allocation>;

#[derive(Debug)]
struct Pair;
struct Cursor {
    left: Edit,
    right: ArenaMoveCursor<Allocation, Edit>,
}

impl MoveCursorSource<Allocation, Edit> for Pair {
    type Resources = ();
    type Cursor<'a> = Cursor;

    fn open_cursor<D: Director<Allocation>>(
        &mut self,
        _: &mut (),
        _: &D,
        _: MoveStreamContext,
    ) -> Cursor {
        Cursor {
            left: change(0, 2),
            right: ArenaMoveCursor::from_moves(std::iter::once(change(1, 4))),
        }
    }
}

impl ResourceMoveCursor<Allocation, Edit, ()> for Cursor {
    type View<'v> = MoveCandidateRef<'v, Allocation, Edit>;

    fn is_repair(_: &Edit) -> bool {
        true
    }

    fn trial<D: Director<Allocation>, F: Fn() -> bool>(
        m: &Edit,
        d: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> <Edit as Move<Allocation>>::Undo {
        let undo = m.do_move(d);
        if d.working_solution().rows == [Some(2), Some(2), Some(1)] {
            assert!(budget.score());
            assert_eq!(d.calculate_score(), SoftScore::of(-5));
        } else {
            assert_eq!(d.working_solution().rows, [Some(2), Some(4), Some(4)]);
            CANCEL.store(true, SeqCst);
            assert!(!budget.score());
            assert!(budget.interrupted);
            assert_eq!(budget.record.scores, 1);
        }
        undo
    }

    fn next_candidate_with_resources<D: Director<Allocation>>(
        &mut self,
        d: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        self.right.next_candidate(d.working_solution())
    }

    fn candidate(&self, id: CandidateId) -> Option<Self::View<'_>> {
        let MoveCandidateRef::Borrowed(right) = self.right.candidate(id)? else {
            unreachable!()
        };
        Some(MoveCandidateRef::Sequential(
            SequentialCompositeMoveRef::from_parts(
                &self.left,
                right,
                0,
                &[0, 1, 2],
                "pair",
                None,
                false,
            ),
        ))
    }

    fn take_candidate(&mut self, _: CandidateId) -> Edit {
        panic!("interrupted pair selected")
    }
    fn apply_owned_candidate<D: Director<Allocation>>(&mut self, _: CandidateId, _: &mut D) {
        panic!("interrupted pair committed")
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.right.release_candidate(id)
    }
    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

#[test]
fn cancel_after_right_edit_before_last_inner_score_charges_only_left_in_both_evaluators() {
    for policy in [EvaluationPolicy::Sequential, EvaluationPolicy::Fixed(2)] {
        CANCEL.store(false, SeqCst);
        let descriptor = SolutionDescriptor::new("Allocation", TypeId::of::<Allocation>());
        let plan = initial();
        let penalties = constraints(&plan);
        let director =
            ScoreDirector::with_replicas(plan, penalties, constraints, &descriptor, |p, _| {
                p.rows.len()
            });
        let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
        scope.start_solving();
        let generation = scope.working_solution_generation();
        solve_local_search_with_resources(
            &mut Pair,
            &mut (),
            &mut HillClimbingAcceptor::new(),
            &mut AcceptedCountForager::new(1, false),
            Some(1),
            policy,
            &mut scope,
        );
        assert!(CANCEL.load(SeqCst));
        let stats = scope.stats();
        assert_eq!(stats.moves_generated(), 1);
        assert_eq!(stats.moves_evaluated(), 1);
        assert_eq!(stats.moves_speculative(), 0);
        assert_eq!(stats.score_calculations(), 2); // Baseline and left preview.
        assert_eq!(stats.moves_accepted(), 0);
        assert_eq!(stats.moves_applied(), 0);
        assert_eq!(scope.working_solution_generation(), generation);
        let d = scope.score_director_mut();
        let baseline = SoftScore::of(-3);
        assert_eq!(d.working_solution().rows, [Some(1); 3]);
        assert_eq!(d.snapshot_score_state().committed_score, Some(baseline));
        assert_eq!(d.fresh_score(), Some(baseline));
        let next = run_trial(&MoveCandidateRef::Borrowed(&change(1, 3)), d, baseline);
        assert!(matches!(next, TrialOutcome::Scored(s) if s == SoftScore::of(-7)));
    }
}
