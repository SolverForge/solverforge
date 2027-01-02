//! Live domain changes and cancellation at the end of a regret scan.

use super::super::super::ListRegretInsertionPhase;
use crate::phase::Phase;
use crate::scope::SolverScope;
use crate::stats::{
    CandidateTraceDisposition, CandidateTraceExecutionPolicy, CandidateTraceHeader,
    CandidateTracePhasePlan,
};
use crate::SolverTerminalReason;
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Default)]
struct Plan {
    routes: [Vec<usize>; 2],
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

fn phase(insert: fn(&mut Plan, usize, usize, usize)) -> ListRegretInsertionPhase<Plan, usize> {
    ListRegretInsertionPhase::new(
        |_| 4,
        |plan| plan.routes.iter().flatten().copied().collect(),
        |_| 2,
        |plan, owner| plan.routes[owner].len(),
        insert,
        |plan, owner, position| plan.routes[owner].remove(position),
        |_, index| index,
        |_, &index| index,
        0,
    )
}

#[test]
fn live_owner_change_removes_both_a_winner_and_a_runner_up() {
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(Plan::default(), descriptor, |_, _| 2);
    let mut scope = SolverScope::new(director);
    scope.start_solving();
    scope.inphase_step_count_limit = Some(2);
    phase(|plan, owner, position, value| plan.routes[owner].insert(position, value))
        .with_element_owner_fn(Some(|plan, &value| {
            match value {
                0 => Some(1),
                1 if !plan.routes[1].is_empty() => Some(2), // No owner remains.
                3 if !plan.routes[1].is_empty() => Some(0), // Keep only the old winner.
                _ => None,
            }
        }))
        .solve(&mut scope);

    // One singleton and three tied pairs, then zero, three and one position.
    assert_eq!(scope.stats().moves_evaluated(), 7 + 3 + 1);
    assert_eq!(scope.stats().moves_applied(), 2);
    assert_eq!(scope.working_solution().routes, [vec![3], vec![0]]);
}

#[test]
fn cancellation_on_the_last_trial_discards_both_retained_choices() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    for cancel in [false, true] {
        let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
        let director = ScoreDirector::simple(Plan::default(), descriptor, |_, _| 2);
        CANCEL.store(false, Ordering::SeqCst);
        let mut scope = SolverScope::new(director).with_terminate(cancel.then_some(&CANCEL));
        scope.enable_candidate_trace(
            CandidateTraceHeader::new(
                "regret-final-trial".into(),
                CandidateTraceExecutionPolicy::known(
                    "test",
                    std::iter::empty::<(String, String)>(),
                ),
                CandidateTracePhasePlan::known(
                    "test",
                    std::iter::empty::<(String, String)>(),
                    Vec::new(),
                ),
                None,
            ),
            8,
        );
        scope.start_solving();
        scope.inphase_move_count_limit = Some(8);
        phase(|plan, owner, position, value| {
            plan.routes[owner].insert(position, value);
            if value == 3 && owner == 1 {
                CANCEL.store(true, Ordering::SeqCst);
            }
        })
        .solve(&mut scope);

        assert_eq!(scope.stats().moves_evaluated(), 8);
        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        assert_eq!(trace.pulls.len(), 8);
        if cancel {
            assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
            assert_eq!(scope.stats().moves_applied(), 0);
            assert!(scope.working_solution().routes.iter().all(Vec::is_empty));
            assert!(trace.pulls.iter().all(|pull| {
                pull.dispositions.last() == Some(&CandidateTraceDisposition::ForagerIgnored)
            }));
        } else {
            assert_eq!(
                scope.terminal_reason(),
                SolverTerminalReason::TerminatedByConfig
            );
            assert_eq!(scope.stats().moves_applied(), 1);
            assert_eq!(scope.working_solution().routes, [vec![0], vec![]]);
        }
    }
}
