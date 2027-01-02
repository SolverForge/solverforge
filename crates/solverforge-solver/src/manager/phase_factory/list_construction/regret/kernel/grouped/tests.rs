//! Live owner admission and restoration across grouped regret sweeps.

use super::super::super::ListRegretInsertionPhase;
use super::*;
use crate::builder::context::bind_runtime_list_source;
use crate::SolverTerminalReason;
use solverforge_core::domain::SolutionDescriptor;
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Default)]
struct Plan {
    routes: [Vec<usize>; 2],
    score: Option<SoftScore>,
    cancel_on_open: bool,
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
fn required_grouped_regret_refreshes_urgency_and_retries_after_cancellation() {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let access = ListRegretInsertionPhase::new(
        |_: &Plan| 6,
        |plan| plan.routes.iter().flatten().copied().collect(),
        |_| 2,
        |plan, owner| plan.routes[owner].len(),
        |plan, owner, position, value| {
            plan.routes[owner].insert(position, value);
            if value == 4 && plan.cancel_on_open {
                CANCEL.store(true, Ordering::SeqCst);
            }
        },
        |plan, owner, position| plan.routes[owner].remove(position),
        |_, index| index,
        |_, &index| index,
        0,
    )
    .with_element_owner_fn(Some(|plan, &value| match value {
        4 if plan.routes[0].is_empty() => Some(0),
        4 | 5 => Some(1),
        _ => Some(0),
    }));
    let groups =
        ListElementGroups::from_hook(6, Some, |i| *i, |i, out| out.extend([i & !1, i | 1]));
    for cancel in [false, true] {
        let mut plan = Plan {
            cancel_on_open: cancel,
            ..Plan::default()
        };
        let (mut source, entries) = bind_runtime_list_source(&access, &plan)
            .unwrap()
            .into_parts();
        let mut pending = &entries[..];
        loop {
            let placement = ListGroupPlacement::locate(
                &groups,
                2,
                |owner| plan.routes[owner].len(),
                |owner, pos| Some(plan.routes[owner][pos]),
            );
            let interrupt = plan.cancel_on_open;
            let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
            let director = ScoreDirector::simple(plan, descriptor, |_, _| 2);
            CANCEL.store(false, Ordering::SeqCst);
            let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
            scope.start_solving();
            let retry = pending.len() == 4;
            scope.inphase_step_count_limit = Some(if retry { 1 } else { 2 });
            run_regret_grouped(
                &access,
                &mut source,
                pending,
                &groups,
                &placement,
                JointBounds::default(),
                StepControlPolicy::for_required_construction(true),
                &mut scope,
            );
            // The first two pairs tie on the only gap. Once [0, 1] wins,
            // [2, 3] has six placements and newly admitted [4, 5] has one.
            if !interrupt {
                assert_eq!(scope.working_solution().routes, [vec![0, 1], vec![4, 5]]);
                assert_eq!(scope.stats().moves_evaluated(), if retry { 7 } else { 9 });
                assert_eq!(scope.stats().moves_applied(), if retry { 1 } else { 2 });
                break;
            }
            assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
            assert_eq!(scope.working_solution().routes, [vec![0, 1], vec![]]);
            assert_eq!(scope.stats().moves_evaluated(), 8);
            assert_eq!(scope.stats().moves_applied(), 1);
            pending = &entries[2..];
            for &index in pending {
                assert_eq!(*source.element(index), index);
            }
            plan = std::mem::take(scope.score_director_mut().working_solution_mut());
            plan.cancel_on_open = false;
        }
    }
}
