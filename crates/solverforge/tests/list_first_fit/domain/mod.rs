solverforge::planning_model! {
    root = "crates/solverforge/tests/list_first_fit/domain";

    mod capacity_plan;
    mod capacity_route;
    mod stop;

    pub use capacity_plan::CapacityPlan;
    pub use capacity_route::CapacityRoute;
    pub use stop::Stop;
}
