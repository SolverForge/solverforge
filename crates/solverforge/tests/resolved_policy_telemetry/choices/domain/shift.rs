use solverforge::prelude::*;

/// A shift assigned to one worker.
#[planning_entity]
pub struct Shift {
    /// Stable row number.
    #[planning_id]
    pub id: usize,

    /// Index into the roster's workers.
    #[planning_variable(value_range_provider = "workers")]
    pub worker: Option<usize>,
}
