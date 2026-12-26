use solverforge::prelude::*;

/// A stop that some route must cover.
#[problem_fact]
pub struct Stop {
    /// Stable stop id.
    #[planning_id]
    pub id: usize,
}
