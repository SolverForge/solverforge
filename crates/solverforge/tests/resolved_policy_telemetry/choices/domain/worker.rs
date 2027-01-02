use solverforge::prelude::*;

/// A worker available for any shift.
#[problem_fact]
pub struct Worker {
    /// Stable worker number.
    #[planning_id]
    pub id: usize,
}
