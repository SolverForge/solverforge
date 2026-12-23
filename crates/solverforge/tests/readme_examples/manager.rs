use super::nurses::{Schedule as MySchedule, Shift};

pub fn manage(problem: MySchedule) {
// readme:begin
use solverforge::{SolverEvent, SolverManager};

static MANAGER: SolverManager<MySchedule> = SolverManager::new();

let (job_id, mut events) = MANAGER.solve(problem).unwrap();

// A fast job may finish before the pause request. Only resume a settled pause.
if let Err(error) = MANAGER.pause(job_id) {
    eprintln!("Pause rejected: {error:?}");
}
while let Some(event) = events.blocking_recv() {
    match event {
        SolverEvent::Paused { .. } => {
            if let Err(error) = MANAGER.resume(job_id) {
                eprintln!("Resume rejected: {error:?}");
                break;
            }
            // Cancel here only to demonstrate early termination.
            if let Err(error) = MANAGER.cancel(job_id) {
                eprintln!("Cancel rejected: {error:?}");
            }
        }
        SolverEvent::Completed { .. } | SolverEvent::Cancelled { .. } => {
            if let Ok(snapshot) = MANAGER.get_snapshot(job_id, None) {
                let analysis = MANAGER.analyze_snapshot(job_id, Some(snapshot.snapshot_revision));
                if let Err(error) = analysis {
                    eprintln!("Analysis unavailable: {error:?}");
                }
            }
            MANAGER.delete(job_id).unwrap();
            break;
        }
        SolverEvent::Failed { error, .. } => {
            eprintln!("Solve failed: {error:?}");
            break;
        }
        _ => {}
    }
}
// readme:end

// A separate caller submits changes while the job is still running.
fn add_shift(job_id: usize, new_shift: Shift) {
// readme:begin
use solverforge::ClosureProblemChange;

let id = MANAGER
    .add_problem_change(
        job_id,
        ClosureProblemChange::<MySchedule, _>::new("add shift", move |director| {
            director.working_solution_mut().shifts.push(new_shift);
        }),
    )
    .unwrap();
// Applied once telemetry.problem_changes_applied >= id.get(); the next
// BestSolution carries the changed problem and may score lower than before.
// readme:end
}
}

pub fn report(solution: MySchedule) {
// readme:begin
use solverforge::analyze;

let analysis = analyze(&solution);

println!("Score: {}", analysis.score);
for constraint in &analysis.constraints {
    println!("  {}: {}", constraint.name, constraint.score);
}
// readme:end
}
