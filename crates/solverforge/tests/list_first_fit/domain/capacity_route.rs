use solverforge::prelude::*;

use super::CapacityPlan;

/// A route with a hard stop limit; every stop past the limit costs one hard
/// point.
#[planning_entity]
pub struct CapacityRoute {
    /// Stable route id.
    #[planning_id]
    pub id: usize,

    /// Stops beyond this length each cost one hard point.
    pub capacity: i64,

    /// The stops the route covers, in order.
    #[planning_list_variable(element_collection = "stop_values", element_owner_fn = "fixed_owner")]
    pub visits: Vec<usize>,
}

/// Every stop may only be covered by route 1 when the plan asks for it.
pub fn fixed_owner(plan: &CapacityPlan, _stop: usize) -> Option<usize> {
    plan.fixed_to_route_one.then_some(1)
}
