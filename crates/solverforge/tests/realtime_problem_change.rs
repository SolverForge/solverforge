//! Real-time problem changes: applied mid-solve, queued while paused, and
//! rejected for finished or unknown jobs.

use solverforge::{
    ClosureProblemChange, Director, ProblemChange, SolverEvent, SolverLifecycleState,
    SolverManager, SolverManagerError,
};

#[path = "realtime_problem_change/domain/mod.rs"]
mod domain;
#[path = "realtime_problem_change/support.rs"]
mod support;

use domain::{Phases, Plan, Task};
use support::{assert_fully_assigned_and_rescored, next_matching, seeded_plan};

// Fixed-step adaptive search over an already assigned plan.
const BOUNDED_TOML: &str = r#"
environment_mode = "full_assert"
random_seed = 7
move_thread_count = "none"
search_policy = "adaptive"
[candidate_trace]
max_entries = 512
[[phases]]
type = "local_search"
score_tie_break = "first"
[phases.termination]
step_count_limit = 8
[phases.acceptor]
type = "hill_climbing"
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "change_move_selector"
selection_order = "original"
[[phases.move_selector.selectors]]
type = "swap_move_selector"
selection_order = "original"
"#;

/// Moves a new task into the solution; construction must assign it.
#[derive(Debug)]
struct AddTask {
    task: Task,
}

impl ProblemChange<Plan> for AddTask {
    fn apply(self: Box<Self>, score_director: &mut dyn Director<Plan>) {
        score_director.working_solution_mut().tasks.push(self.task);
    }
}

fn new_task(id: &str) -> AddTask {
    AddTask {
        task: Task {
            id: id.to_string(),
            weight: 4,
            resource_idx: None,
        },
    }
}

#[test]
fn mid_solve_change_is_applied_assigned_and_rescored() {
    static MANAGER: SolverManager<Plan> = SolverManager::new();

    let (job_id, mut receiver) = MANAGER
        .solve(seeded_plan(Phases::ConstructionAndSearch))
        .expect("job starts");
    let mut next_event = || receiver.blocking_recv().expect("event stream stays open");
    next_matching(&mut next_event, |event| match event {
        SolverEvent::BestSolution { solution, .. } => Some(solution),
        _ => None,
    });

    let id = MANAGER
        .add_problem_change(job_id, new_task("task-new"))
        .expect("a solving job accepts a problem change");
    assert_eq!(id.get(), 1);

    // The applied change is announced by progress before the changed
    // solution is published.
    let mut saw_progress = false;
    let (solution, best_score) = next_matching(&mut next_event, |event| match event {
        SolverEvent::Progress { metadata } if metadata.telemetry.problem_changes_applied == 1 => {
            saw_progress = true;
            None
        }
        SolverEvent::BestSolution { metadata, solution }
            if metadata.telemetry.problem_changes_applied == 1 =>
        {
            let phases: Vec<_> = metadata
                .telemetry
                .phases
                .iter()
                .map(|phase| phase.phase_type.as_str())
                .collect();
            assert!(
                phases.len() >= 2
                    && phases
                        .iter()
                        .filter(|&&phase| phase == "Construction Heuristic")
                        .count()
                        == 2
                    && phases.last() == Some(&"Construction Heuristic"),
                "the change restarts the phase sequence with construction: {phases:?}"
            );
            Some((solution, metadata.best_score))
        }
        _ => None,
    });
    assert!(
        saw_progress,
        "progress must report the applied change first"
    );
    assert_eq!(solution.tasks.len(), 13);
    assert!(solution.tasks.iter().any(|task| task.id == "task-new"));
    assert_fully_assigned_and_rescored(&solution, best_score);

    MANAGER.cancel(job_id).expect("cancel the running job");
    assert!(matches!(
        MANAGER.add_problem_change(job_id, new_task("too-late")),
        Err(SolverManagerError::InvalidStateTransition {
            action: "add_problem_change",
            ..
        })
    ));
    let telemetry = next_matching(&mut next_event, |event| match event {
        SolverEvent::Cancelled { metadata } => Some(metadata.telemetry),
        _ => None,
    });
    assert_eq!(telemetry.problem_changes_applied, 1);
    assert!(matches!(
        MANAGER.add_problem_change(job_id, new_task("after-cancel")),
        Err(SolverManagerError::InvalidStateTransition {
            action: "add_problem_change",
            state: SolverLifecycleState::Cancelled,
            ..
        })
    ));
    MANAGER.delete(job_id).expect("delete the cancelled job");
}

#[test]
fn paused_job_applies_queued_changes_after_resume_in_submission_order() {
    static MANAGER: SolverManager<Plan> = SolverManager::new();

    let (job_id, mut receiver) = MANAGER
        .solve(seeded_plan(Phases::ConstructionAndSearch))
        .expect("job starts");
    let mut next_event = || receiver.blocking_recv().expect("event stream stays open");
    next_matching(&mut next_event, |event| match event {
        SolverEvent::BestSolution { .. } => Some(()),
        _ => None,
    });
    MANAGER.pause(job_id).expect("pause the running job");
    next_matching(&mut next_event, |event| match event {
        SolverEvent::Paused { .. } => Some(()),
        _ => None,
    });

    let first = MANAGER
        .add_problem_change(job_id, new_task("task-new"))
        .expect("a paused job accepts a problem change");
    // Renaming the added task panics unless the first change ran before it.
    let second = MANAGER
        .add_problem_change(
            job_id,
            ClosureProblemChange::<Plan, _>::new("rename added task", |director| {
                let task = director
                    .working_solution_mut()
                    .tasks
                    .iter_mut()
                    .find(|task| task.id == "task-new")
                    .expect("changes apply in submission order");
                task.id = "task-renamed".to_string();
            }),
        )
        .expect("a paused job accepts a second problem change");
    assert_eq!((first.get(), second.get()), (1, 2));

    let status = MANAGER.get_status(job_id).expect("paused status");
    assert_eq!(status.lifecycle_state, SolverLifecycleState::Paused);
    assert_eq!(status.telemetry.problem_changes_applied, 0);
    let snapshot = MANAGER
        .get_snapshot(job_id, None)
        .expect("paused job keeps its checkpoint");
    assert_eq!(
        snapshot.solution.tasks.len(),
        12,
        "a paused job is never mutated"
    );

    MANAGER.resume(job_id).expect("resume the paused job");
    next_matching(&mut next_event, |event| match event {
        SolverEvent::Resumed { .. } => Some(()),
        _ => None,
    });
    let (solution, best_score) = next_matching(&mut next_event, |event| match event {
        SolverEvent::BestSolution { metadata, solution } => {
            let applied = metadata.telemetry.problem_changes_applied;
            assert_ne!(applied, 1, "both queued changes apply in one batch");
            if applied == 0 {
                assert_eq!(solution.tasks.len(), 12);
                return None;
            }
            Some((solution, metadata.best_score))
        }
        _ => None,
    });
    assert_eq!(solution.tasks.len(), 13);
    assert!(solution.tasks.iter().any(|task| task.id == "task-renamed"));
    assert!(solution.tasks.iter().all(|task| task.id != "task-new"));
    assert_fully_assigned_and_rescored(&solution, best_score);

    MANAGER.cancel(job_id).expect("cancel the running job");
    next_matching(&mut next_event, |event| match event {
        SolverEvent::Cancelled { .. } => Some(()),
        _ => None,
    });
    MANAGER.delete(job_id).expect("delete the cancelled job");
}

#[test]
fn completed_and_unknown_jobs_reject_problem_changes() {
    static MANAGER: SolverManager<Plan> = SolverManager::new();

    assert_eq!(
        MANAGER
            .add_problem_change(99, new_task("nowhere"))
            .unwrap_err(),
        SolverManagerError::JobNotFound { job_id: 99 }
    );

    let (job_id, mut receiver) = MANAGER
        .solve(seeded_plan(Phases::ConstructionOnly))
        .expect("job starts");
    let mut next_event = || receiver.blocking_recv().expect("event stream stays open");
    let solution = next_matching(&mut next_event, |event| match event {
        SolverEvent::Completed { solution, .. } => Some(solution),
        _ => None,
    });
    assert_eq!(solution.tasks.len(), 12);

    assert_eq!(
        MANAGER
            .add_problem_change(job_id, new_task("too-late"))
            .unwrap_err(),
        SolverManagerError::InvalidStateTransition {
            job_id,
            action: "add_problem_change",
            state: SolverLifecycleState::Completed,
        }
    );
    MANAGER.delete(job_id).expect("delete the completed job");
}

/// The default runtime's local search stops on its own, so the change is
/// queued while the job is paused before it can finish; an attempt whose job
/// completed first is retried.
#[test]
fn default_runtime_job_reconstructs_after_a_change() {
    static MANAGER: SolverManager<Plan> = SolverManager::new();

    for _attempt in 0..20 {
        let (job_id, mut receiver) = MANAGER
            .solve(seeded_plan(Phases::Default))
            .expect("job starts");
        let mut next_event = || receiver.blocking_recv().expect("event stream stays open");
        let paused = MANAGER.pause(job_id).is_ok()
            && next_matching(&mut next_event, |event| match event {
                SolverEvent::Paused { .. } => Some(true),
                SolverEvent::Completed { .. } => Some(false),
                _ => None,
            });
        let queued = paused
            && MANAGER
                .add_problem_change(job_id, new_task("task-new"))
                .is_ok();
        if paused {
            MANAGER.resume(job_id).expect("resume the paused job");
        }
        let (solution, metadata) = next_matching(&mut next_event, |event| match event {
            SolverEvent::Completed { metadata, solution } => Some((solution, metadata)),
            _ => None,
        });
        MANAGER.delete(job_id).expect("delete the completed job");
        if !queued {
            continue;
        }

        assert_eq!(metadata.telemetry.problem_changes_applied, 1);
        assert_eq!(solution.tasks.len(), 13);
        assert_fully_assigned_and_rescored(&solution, metadata.best_score);
        return;
    }
    panic!("no attempt queued a change before the default runtime completed");
}
#[test]
fn restart_discards_stale_choice_totals() {
    assert!(restart_choice_totals(new_task("revision")) >= 16);
}

#[test]
fn restart_without_legal_moves_discards_previous_commits() {
    let change = ClosureProblemChange::<Plan, _>::new("leave one assignment", |director| {
        let plan = director.working_solution_mut();
        plan.tasks.truncate(1);
        plan.resources.truncate(1);
        plan.tasks[0].resource_idx = Some(0);
    });
    assert_eq!(restart_choice_totals(change), 0);
}

fn restart_choice_totals(change: impl ProblemChange<Plan> + 'static) -> u64 {
    static MANAGER: SolverManager<Plan> = SolverManager::new();
    let (job, mut receiver) = MANAGER.solve(seeded_plan(Phases::Adaptive)).unwrap();
    let mut next = || receiver.blocking_recv().unwrap();
    let mut wait_for_search = |revision: u64| {
        next_matching(&mut next, |event| {
            let SolverEvent::Progress { metadata } = event else {
                return None;
            };
            let telemetry = &metadata.telemetry;
            let phase = telemetry.phases.last()?;
            (telemetry.problem_changes_applied == revision
                && phase.phase_type == "Local Search"
                && phase.step_count >= 16
                && telemetry
                    .phases
                    .iter()
                    .filter(|p| p.phase_type == "Local Search")
                    .count()
                    == revision as usize + 1)
                .then_some(phase.moves_applied)
        })
    };
    assert!(wait_for_search(0) > 0);
    MANAGER.add_problem_change(job, change).unwrap();
    wait_for_search(1);
    MANAGER.cancel(job).unwrap();
    let last = next_matching(&mut next, |event| match event {
        SolverEvent::Cancelled { metadata } => metadata.telemetry.phases.into_iter().last(),
        _ => None,
    });
    let trace = MANAGER
        .get_telemetry_detail(job)
        .unwrap()
        .candidate_trace
        .unwrap();
    MANAGER.delete(job).unwrap();
    assert!(trace.truncated);
    let choices: Vec<_> = trace
        .search_choices()
        .filter(|row| row.final_share.is_some())
        .collect();
    assert_eq!(choices.len(), 2);
    assert!(choices.iter().all(|row| row.search == 0));
    assert!(last.step_count >= 16);
    // Acceptor history advances even on steps without a winner.
    assert_eq!(
        choices.iter().map(|row| row.commits).sum::<u64>(),
        last.moves_applied
    );
    last.moves_applied
}

#[test]
fn fact_change_inside_preview_restarts_and_next_job_matches_fresh_manager() {
    use std::sync::{Once, OnceLock};

    static MANAGER: SolverManager<Plan> = SolverManager::new();
    static FRESH: SolverManager<Plan> = SolverManager::new();
    static JOB: OnceLock<usize> = OnceLock::new();
    static SUBMIT: Once = Once::new();

    fn assigned() -> Plan {
        let mut plan = seeded_plan(Phases::Adaptive);
        plan.config = BOUNDED_TOML;
        for task in &mut plan.tasks {
            task.resource_idx = Some(0);
        }
        plan
    }

    fn revised() -> Plan {
        let mut plan = assigned();
        plan.tasks.truncate(5);
        plan.resources.truncate(2);
        plan
    }

    // The first task starts on resource zero. Scoring a different placement
    // before the first commit can only happen inside a local-search trial.
    support::ON_PREVIEW
        .set(|| {
            SUBMIT.call_once(|| {
                let change = ClosureProblemChange::<Plan, _>::new("shrink ranges", |director| {
                    let plan = director.working_solution_mut();
                    assert!(plan.tasks.iter().all(|task| task.resource_idx == Some(0)));
                    *plan = revised();
                });
                MANAGER.add_problem_change(*JOB.wait(), change).unwrap();
            });
        })
        .unwrap();

    let run = |manager: &'static SolverManager<Plan>, interrupt: bool| {
        let mut input = revised();
        if interrupt {
            input = assigned();
            input.tasks[0].id = support::PREVIEW_TASK.into();
        }
        let (job, mut events) = manager.solve(input).unwrap();
        if interrupt {
            JOB.set(job).unwrap();
        }
        let (solution, metadata) = loop {
            match events.blocking_recv().unwrap() {
                SolverEvent::Completed { solution, metadata } => break (solution, metadata),
                SolverEvent::Failed { error, .. } => panic!("{error}"),
                SolverEvent::Cancelled { .. } => panic!("unexpected cancellation"),
                _ => {}
            }
        };
        let telemetry = metadata.telemetry;
        assert_eq!(telemetry.problem_changes_applied, u64::from(interrupt));
        let phases: Vec<_> = telemetry
            .phases
            .iter()
            .filter(|phase| phase.phase_type == "Local Search")
            .collect();
        assert_eq!(phases.len(), 1 + usize::from(interrupt));
        if interrupt {
            assert_eq!(phases[0].moves_applied, 0);
        }
        let trace = manager
            .get_telemetry_detail(job)
            .unwrap()
            .candidate_trace
            .unwrap();
        manager.delete(job).unwrap();
        let choices: Vec<_> = trace.search_choices().collect();
        let siblings = choices.iter().filter(|r| r.final_share.is_some());
        assert_eq!(siblings.count(), 2);
        assert!(choices.iter().any(|r| r.new_bests > 0));
        assert_fully_assigned_and_rescored(&solution, metadata.best_score);
        assert_eq!(solution.resources, revised().resources);
        assert_eq!(solution.tasks.len(), 5);
        assert!(solution.tasks.iter().all(|t| t.resource_idx.unwrap() < 2));
        (solution.tasks, solution.score, choices)
    };

    let restarted = run(&MANAGER, true);
    let next = run(&MANAGER, false);
    let fresh = run(&FRESH, false);
    assert_eq!(restarted, fresh);
    assert_eq!(next, fresh);
}
