use super::{Route, Stop};
use solverforge::prelude::*;

/// Routes with cumulative times and a sum of arrival times.
#[planning_solution]
#[shadow_variable_updates(
    list_owner = "routes",
    previous_field = "previous",
    cascading_listener = "arrive",
    entity_aggregate = "total:sum:elapsed"
)]
pub struct Plan {
    /// List owners.
    #[planning_entity_collection]
    pub routes: Vec<Route>,
    /// List elements.
    #[problem_fact_collection]
    pub stops: Vec<Stop>,
    /// Current score.
    #[planning_score]
    pub score: Option<HardSoftScore>,
}

impl Plan {
    pub(super) fn arrive(&mut self, index: usize) {
        let prior = self.stops[index]
            .previous
            .map_or(0, |i| self.stops[i].elapsed);
        self.stops[index].elapsed = prior + index + 1;
    }
}
