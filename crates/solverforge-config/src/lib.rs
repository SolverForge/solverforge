//! Configuration system for SolverForge.
//!
//! Load solver configuration from TOML files to control termination,
//! phases, and acceptors without code changes.
//!
//! # Examples
//!
//! Load configuration from TOML string:
//!
//! ```
//! use solverforge_config::SolverConfig;
//! use std::time::Duration;
//!
//! let config = SolverConfig::from_toml_str(r#"
//! [termination]
//! seconds_spent_limit = 30
//! unimproved_seconds_spent_limit = 5
//!
//! [[phases]]
//! type = "construction_heuristic"
//! construction_heuristic_type = "first_fit"
//!
//! [[phases]]
//! type = "local_search"
//! [phases.acceptor]
//! type = "late_acceptance"
//! late_acceptance_size = 400
//! "#).unwrap();
//!
//! assert_eq!(config.time_limit(), Some(Duration::from_secs(30)));
//! assert_eq!(config.phases.len(), 2);
//! ```
//!
//! Load a file and handle a missing or invalid one explicitly:
//!
//! ```no_run
//! use solverforge_config::{ConfigError, SolverConfig};
//!
//! fn load() -> Result<SolverConfig, ConfigError> {
//!     SolverConfig::load("solver.toml")
//! }
//! ```

mod acceptor;
mod director;
mod error;
mod forager;
mod move_selector;
mod phase;
mod solver_config;
mod termination;

pub use acceptor::{
    AcceptorConfig, DiversifiedLateAcceptanceConfig, GreatDelugeConfig, HardRegressionPolicyConfig,
    LateAcceptanceConfig, SimulatedAnnealingCalibrationConfig, SimulatedAnnealingConfig,
    StepCountingHillClimbingConfig, TabuSearchConfig,
};
pub use director::DirectorConfig;
pub use error::ConfigError;
pub use forager::{AcceptedCountForagerConfig, ForagerConfig, ScoreTieBreak};
pub use move_selector::{
    CartesianProductConfig, ChangeMoveConfig, CompoundConflictRepairMoveSelectorConfig,
    ConflictRepairMoveSelectorConfig, GroupedScalarMoveSelectorConfig, KOptMoveSelectorConfig,
    LimitedNeighborhoodConfig, ListChangeMoveConfig, ListGroupChangeMoveConfig,
    ListGroupSwapMoveConfig, ListPermuteMoveConfig, ListPrecedenceMoveConfig,
    ListReverseMoveConfig, ListRuinMoveSelectorConfig, ListRuinSourceStrategy, ListSwapMoveConfig,
    MoveSelectorConfig, NearbyChangeMoveConfig, NearbyListChangeMoveConfig,
    NearbyListSwapMoveConfig, NearbySwapMoveConfig, PillarChangeMoveConfig, PillarSwapMoveConfig,
    RecreateHeuristicType, RuinRecreateMoveSelectorConfig, SelectionOrder, SublistChangeMoveConfig,
    SublistSwapMoveConfig, SwapMoveConfig, UnionMoveSelectorConfig, UnionSelectionOrder,
    UnionWeighting, VariableTargetConfig,
};
pub use phase::{
    ConstructionHeuristicConfig, ConstructionHeuristicType, ConstructionObligation,
    CustomPhaseConfig, LocalSearchConfig, LocalSearchType, PartitionedSearchConfig, PhaseConfig,
    SearchPolicy,
};
pub use solver_config::{
    CandidateTraceConfig, EnvironmentMode, MoveThreadCount, SolverConfig, SolverConfigOverride,
    REPRODUCIBLE_RANDOM_SEED,
};
pub use termination::TerminationConfig;

#[cfg(test)]
mod tests;
