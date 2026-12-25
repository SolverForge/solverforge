use solverforge::prelude::*;

#[planning_entity]
pub struct Route {
    #[planning_id]
    pub id: usize,
    pub occupancy_cost: i64,

    #[planning_list_variable(element_collection = "visits")]
    pub visits: Vec<usize>,
}
