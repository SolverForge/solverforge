use solverforge::prelude::*;

/// A vehicle's route with its totals.
#[planning_entity]
pub struct Route {
    /// Stable route id.
    #[planning_id]
    pub id: usize,

    /// The locations visited, in order.
    #[planning_list_variable(element_collection = "locations", domain = "cvrp")]
    pub visits: Vec<usize>,

    /// Distance from depot to depot (shadow).
    pub distance: i64,

    /// Demand of all visits (shadow).
    pub load: i64,
}
