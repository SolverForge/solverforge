use solverforge::prelude::*;
use solverforge::SolverConfig;

use super::{Shift, Worker};

/// Two competing repairs for an overloaded worker.
#[planning_solution(
    constraints = "constraints",
    config = "solver_config",
    conflict_repairs = "repairs"
)]
pub struct Roster {
    /// Workers available for assignment.
    #[problem_fact_collection]
    pub workers: Vec<Worker>,

    /// Shifts in planning order.
    #[planning_entity_collection]
    pub shifts: Vec<Shift>,

    /// One hard penalty per pair sharing a worker.
    #[planning_score]
    pub score: Option<HardSoftScore>,

    /// Configuration for this manager job.
    pub solver_toml: String,
}

fn solver_config(roster: &Roster, _: SolverConfig) -> SolverConfig {
    SolverConfig::from_toml_str(&roster.solver_toml).unwrap()
}

fn constraints() -> impl ConstraintSet<Roster, HardSoftScore> {
    (ConstraintFactory::<Roster, HardSoftScore>::new()
        .for_each(Roster::shifts())
        .join(joiner::equal(|shift: &Shift| shift.worker))
        .penalize(|_: &Shift, _: &Shift| HardSoftScore::ONE_HARD)
        .named("shared worker"),)
}

fn transfer(row: usize, worker: usize) -> RepairCandidate<Roster> {
    let target = Roster::shifts().scalar("worker");
    RepairCandidate::new("transfer", vec![target.set(row, Some(worker))])
}

fn repairs() -> Vec<ConflictRepair<Roster>> {
    // Two losses then a gain consume a full 2:1 cycle in both policies.
    // After six cycles the second lane can also offer a winning transfer.
    vec![
        ConflictRepair::new("advance", |roster: &Roster, _| {
            let row = roster
                .shifts
                .iter()
                .position(|s| s.worker == Some(0))
                .unwrap();
            vec![transfer(40, 0), transfer(row, 1)]
        }),
        ConflictRepair::new("alternative", |roster: &Roster, _| {
            vec![if roster.shifts[5].worker == Some(1) {
                transfer(7, 2)
            } else {
                transfer(41, 0)
            }]
        }),
    ]
}
