solverforge::planning_model! {
    root = "crates/solverforge/tests/list_route_totals/domain";

    mod plan;
    mod route;

    pub use plan::{build_plan, Plan, DEMANDS};
    pub use route::Route;
}
