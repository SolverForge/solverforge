use solverforge::prelude::*;

/// A stop with derived arrival time.
#[problem_fact]
pub struct Stop {
    /// Stop identity.
    #[planning_id]
    pub id: usize,
    /// Previous stop on the route.
    pub previous: Option<usize>,
    /// Time since the start of the route.
    pub elapsed: usize,
}
