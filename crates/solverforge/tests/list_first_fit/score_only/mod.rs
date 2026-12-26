solverforge::planning_model! {
    root = "crates/solverforge/tests/list_first_fit/score_only";

    mod bare_plan;
    mod simple_route;
    mod stop;

    pub use bare_plan::BarePlan;
    pub use simple_route::SimpleRoute;
    pub use stop::Stop;
}
