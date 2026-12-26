solverforge::planning_model! {
    root = "crates/solverforge-macros/tests/ui/fail/element_shadows_on_list_element_collection/domain";

    mod route;
    mod plan;

    pub use route::Route;
    pub use plan::Plan;
}
