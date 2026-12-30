solverforge::planning_model! {
    root = "crates/solverforge/tests/cascading_listener";
    mod plan;
    mod route;
    mod stop;
    pub use plan::Plan;
    pub use route::Route;
    pub use stop::Stop;
}
