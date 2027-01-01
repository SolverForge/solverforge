//! Apply a change after the parallel forager has retained a complete recipe.
//! Unlike a queued interrupt, this reaches the generation check at commit.
use super::*;
use crate::heuristic::selector::move_selector::ResourceMoveCursor;
use crate::phase::localsearch::phase::candidates::CandidateLoopState;
use crate::realtime::problem_change::ProblemChange;
use crate::scope::StepScope;
use crate::stats::choice::Observe;

impl<S, D, M, P> StepEvaluator<S, D, M> for (EvaluatorPool<S, D>, Option<P>)
where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
    P: ProblemChange<S> + 'static,
{
    fn step_started<B: ProgressCallback<S>>(&mut self, scope: &SolverScope<'_, S, D, B>) {
        StepEvaluator::<S, D, M>::step_started(&mut self.0, scope);
    }

    fn evaluate_candidates<B, C, R, A, F>(
        &mut self,
        cursor: &mut C,
        resources: &mut R,
        step: &mut StepScope<'_, '_, '_, S, D, B>,
        last: S::Score,
        acceptor: &mut A,
        forager: &mut F,
        signatures: bool,
        state: CandidateLoopState,
        work: &mut impl Observe,
    ) -> CandidateLoopState
    where
        B: ProgressCallback<S>,
        C: ResourceMoveCursor<S, M, R>,
        A: Acceptor<S>,
        F: LocalSearchForager<S, M>,
    {
        let state = StepEvaluator::<S, D, M>::evaluate_candidates(
            &mut self.0,
            cursor,
            resources,
            step,
            last,
            acceptor,
            forager,
            signatures,
            state,
            work,
        );
        assert!(!state.interrupted);
        assert!(state.repair.as_ref().unwrap().1.placements.is_some());
        if let Some(change) = self.1.take() {
            let scope = step.phase_scope_mut().solver_scope_mut();
            let revision = scope.solution_revision();
            assert!(scope
                .apply_problem_changes(vec![Box::new(change)])
                .unwrap()
                .is_some());
            assert_eq!(scope.solution_revision(), revision);
        }
        state
    }

    fn step_selected(&mut self, apply: impl Fn(&mut D) + Sync, score: S::Score) {
        StepEvaluator::<S, D, M>::step_selected(&mut self.0, apply, score);
    }

    fn step_committed(&mut self, generation: u64) {
        StepEvaluator::<S, D, M>::step_committed(&mut self.0, generation);
    }
}
