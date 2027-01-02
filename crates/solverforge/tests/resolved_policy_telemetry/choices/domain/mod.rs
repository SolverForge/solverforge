solverforge::planning_model! {
    root = "crates/solverforge/tests/resolved_policy_telemetry/choices/domain";

    mod roster;
    mod shift;
    mod worker;

    pub use roster::Roster;
    pub use shift::Shift;
    pub use worker::Worker;
}
