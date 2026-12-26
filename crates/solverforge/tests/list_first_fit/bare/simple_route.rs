use solverforge::prelude::*;

/// A route with a hard stop limit; every stop past the limit costs one hard
/// point.
#[planning_entity]
pub struct SimpleRoute {
    /// Stable route id.
    #[planning_id]
    pub id: usize,

    /// Stops beyond this length each cost one hard point.
    pub capacity: i64,

    /// The stops the route covers, in order.
    #[planning_list_variable(element_collection = "stop_values", first_fit_capacity = "capacity")]
    pub visits: Vec<usize>,
}
