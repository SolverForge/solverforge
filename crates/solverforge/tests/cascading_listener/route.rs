use solverforge::prelude::*;

/// A route and its derived total.
#[planning_entity]
pub struct Route {
    /// Route identity.
    #[planning_id]
    pub id: usize,
    /// Ordered stop indices.
    #[planning_list_variable(element_collection = "stops")]
    pub stops: Vec<usize>,
    /// Sum of arrival times.
    pub total: usize,
}
