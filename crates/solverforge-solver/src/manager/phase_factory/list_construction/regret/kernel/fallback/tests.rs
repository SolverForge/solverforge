//! Cancellation during owner setup and on the last owner-restricted append.

use super::super::super::ListRegretInsertionPhase;
use super::super::run_regret;
use crate::builder::context::bind_runtime_list_source;
use crate::scope::{SolverScope, StepControlPolicy};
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

#[test]
fn owner_slots_stop_before_reservation_and_between_initialization_chunks() {
    use super::{zeroed_slots, GENERATION_POLL_INTERVAL};

    assert!(zeroed_slots(usize::MAX, || true).is_none());
    let count = 2 * GENERATION_POLL_INTERVAL + 1;
    let mut polls = 0;
    let interrupted = zeroed_slots(count, || {
        polls += 1;
        polls == 2
    });
    assert!(interrupted.is_none());
    assert_eq!(polls, 2);

    let mut polls = 0;
    let slots = zeroed_slots(count, || {
        polls += 1;
        false
    })
    .unwrap();
    assert_eq!(polls, 3);
    assert_eq!(slots, vec![0; count]);
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Cancel {
    #[default]
    Never,
    Blocked,
    Length,
    Progress,
    Commit,
}

#[derive(Clone, Default)]
struct Plan {
    route: Vec<usize>,
    cancel: Cancel,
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
fn final_append_preserves_source_until_commit_and_settles_cancellation() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    // One fixed owner puts the work estimate above the best-insertion budget.
    const COUNT: usize = 256;
    let access = ListRegretInsertionPhase::<Plan, usize>::new(
        |_| COUNT,
        |_| Vec::new(),
        |_| 1,
        |plan, _| {
            if plan.cancel == Cancel::Length && plan.route.len() == COUNT - 1 {
                CANCEL.store(true, Ordering::SeqCst);
            }
            plan.route.len()
        },
        |plan, _, position, value| {
            plan.route.insert(position, value);
            if plan.cancel == Cancel::Commit && value == COUNT - 1 {
                CANCEL.store(true, Ordering::SeqCst);
            }
        },
        |plan, _, position| plan.route.remove(position),
        |_, index| index,
        |_, &index| index,
        0,
    )
    .with_element_owner_fn(Some(|plan, _| {
        if plan.cancel == Cancel::Blocked && plan.route.len() == COUNT - 1 {
            CANCEL.store(true, Ordering::SeqCst);
            return Some(1);
        }
        Some(0)
    }));
    for cancel in [
        Cancel::Never,
        Cancel::Blocked,
        Cancel::Length,
        Cancel::Progress,
        Cancel::Commit,
    ] {
        CANCEL.store(false, Ordering::SeqCst);
        let plan = Plan {
            cancel,
            ..Plan::default()
        };
        let (mut source, entries) = bind_runtime_list_source(&access, &plan)
            .unwrap()
            .into_parts();
        let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
        let director = ScoreDirector::simple(plan, descriptor, |_, _| 1);
        let mut scope = SolverScope::new_with_callback(
            director,
            |progress: crate::scope::SolverProgressRef<'_, Plan>| {
                if cancel == Cancel::Progress
                    && progress.kind == crate::scope::SolverProgressKind::Progress
                {
                    CANCEL.store(true, Ordering::SeqCst);
                }
            },
            Some(&CANCEL),
            None,
        );
        scope.enable_candidate_trace(
            CandidateTraceHeader::new(
                "regret-final-append".into(),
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
            COUNT,
        );
        scope.start_solving();
        scope.inphase_move_count_limit = Some(COUNT as u64);
        run_regret(
            &access,
            &mut source,
            &entries,
            StepControlPolicy::ObserveConfigLimits,
            &mut scope,
        );

        if cancel == Cancel::Progress {
            assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
            assert_eq!(scope.stats().moves_evaluated(), 1);
            assert_eq!(scope.stats().moves_applied(), 0);
            assert_eq!(*source.element(0), 0);
            let trace = scope.stats().snapshot().candidate_trace.unwrap();
            assert_eq!(
                trace.pulls[0].dispositions,
                [
                    CandidateTraceDisposition::Evaluated,
                    CandidateTraceDisposition::ForagerIgnored
                ]
            );
            continue;
        }
        let committed = if matches!(cancel, Cancel::Blocked | Cancel::Length) {
            assert_eq!(*source.element(COUNT - 1), COUNT - 1);
            COUNT - 1
        } else {
            COUNT
        };
        if cancel != Cancel::Never {
            assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
        }
        assert!(scope
            .working_solution()
            .route
            .iter()
            .copied()
            .eq(0..committed));
        assert_eq!(scope.stats().moves_evaluated(), committed as u64);
        assert_eq!(scope.stats().moves_applied(), committed as u64);
        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        assert_eq!(trace.pulls.len(), committed);
        assert!(trace
            .pulls
            .iter()
            .all(|pull| { pull.dispositions.last() == Some(&CandidateTraceDisposition::Applied) }));
    }
}
