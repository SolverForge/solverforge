use std::num::{NonZeroU32, NonZeroU8};

use serde::{Deserialize, Serialize};

use crate::acceptor::AcceptorConfig;
use crate::forager::{ForagerConfig, ScoreTieBreak};
use crate::move_selector::{MoveSelectorConfig, VariableTargetConfig};

/// How eligible searches schedule work. At solver scope this also controls
/// scarcity ordering in required grouped assignment construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchPolicy {
    /// Keep declared weights throughout the phase.
    Static,
    /// Learn shares from committed progress and consumed work.
    Adaptive,
}
use crate::solver_config::MoveThreadCount;
use crate::termination::TerminationConfig;

/// Phase configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PhaseConfig {
    /// Construction heuristic phase.
    ConstructionHeuristic(ConstructionHeuristicConfig),

    /// Local search phase.
    LocalSearch(LocalSearchConfig),

    /// Partitioned search phase.
    PartitionedSearch(PartitionedSearchConfig),

    /// Custom phase.
    Custom(CustomPhaseConfig),
}

fn default_k() -> usize {
    2
}

/// Construction heuristic configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct ConstructionHeuristicConfig {
    /// Type of construction heuristic.
    #[serde(default)]
    pub construction_heuristic_type: ConstructionHeuristicType,

    /// Whether nullable scalar variables may keep their current unassigned value during
    /// construction, or must receive a candidate when one exists. Scalar
    /// heuristics only; a list heuristic rejects any value but the default.
    #[serde(default)]
    pub construction_obligation: ConstructionObligation,

    /// Optional variable target.
    #[serde(flatten)]
    pub target: VariableTargetConfig,

    /// Cuts per k-opt move of `list_k_opt` construction, from 2 to 5 (default
    /// 2). Other heuristics do not use it, and setting it for them is an error.
    #[serde(default = "default_k")]
    pub k: usize,

    /// Optional cap for scalar value candidates generated per entity. Scalar
    /// heuristics only; a list heuristic rejects it.
    pub value_candidate_limit: Option<usize>,

    /// Optional named scalar group for atomic grouped scalar construction.
    pub group_name: Option<String>,

    /// Optional cap for grouped scalar candidates generated per provider call.
    /// Requires `group_name`; a list heuristic rejects it.
    pub group_candidate_limit: Option<usize>,

    /// Bounds `list_clarke_wright` savings to each element's nearest
    /// neighbours: a pair is scored only when one element is among the other's
    /// `savings_neighbors` nearest, so the savings list holds about
    /// `savings_neighbors` entries per element instead of one per pair. Absent,
    /// every pair is scored. Zero does not parse; other heuristics reject it.
    pub savings_neighbors: Option<NonZeroU32>,

    /// With element groups: most positions from one member of a group placed
    /// jointly by `list_cheapest_insertion` or `list_regret_insertion` to the
    /// next; `1` keeps members adjacent. Omitted: every placement. Other
    /// heuristics, and lists without groups, reject it.
    pub max_member_distance: Option<NonZeroU8>,

    /// With element groups: tries every placement of a group on at most this
    /// many owners, the ones where it fits best contiguously, in
    /// `list_cheapest_insertion` or `list_regret_insertion`. Omitted: every
    /// owner the group allows. Other heuristics, and lists without groups,
    /// reject it.
    pub max_group_owners: Option<NonZeroU8>,

    /// Phase termination configuration.
    pub termination: Option<TerminationConfig>,
}

impl Default for ConstructionHeuristicConfig {
    fn default() -> Self {
        Self {
            construction_heuristic_type: ConstructionHeuristicType::default(),
            construction_obligation: ConstructionObligation::default(),
            target: VariableTargetConfig::default(),
            k: default_k(),
            value_candidate_limit: None,
            group_name: None,
            group_candidate_limit: None,
            savings_neighbors: None,
            max_member_distance: None,
            max_group_owners: None,
            termination: None,
        }
    }
}

/// Construction obligation for nullable scalar variables.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstructionObligation {
    /// Preserve current behavior: unassigned nullable variables may remain unassigned.
    #[default]
    PreserveUnassigned,

    /// If a nullable scalar variable is unassigned and has a doable candidate, construction
    /// must assign one instead of comparing against the unassigned baseline.
    AssignWhenCandidateExists,
}

/// Construction heuristic types.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstructionHeuristicType {
    /// First fit takes the first doable required scalar value. List elements
    /// go at the front of their fixed owner or the first available owner
    /// under the declared first-fit capacity. Without a limit, generated
    /// lists may compare one alternate owner on a hard-score conflict.
    #[default]
    FirstFit,

    /// First fit decreasing. Scalar-only; requires `construction_entity_order_key`.
    FirstFitDecreasing,

    /// Weakest fit heuristic. Scalar-only; requires `construction_value_order_key`.
    WeakestFit,

    /// Weakest fit decreasing. Scalar-only; requires both scalar construction order keys.
    WeakestFitDecreasing,

    /// Strongest fit heuristic. Scalar-only; requires `construction_value_order_key`.
    StrongestFit,

    /// Strongest fit decreasing. Scalar-only; requires both scalar construction order keys.
    StrongestFitDecreasing,

    /// Cheapest insertion (greedy, scalar variables).
    CheapestInsertion,

    /// Allocate entity from queue. Scalar-only; requires `construction_entity_order_key`.
    AllocateEntityFromQueue,

    /// Allocate to value from queue. Scalar-only; requires `construction_value_order_key`.
    AllocateToValueFromQueue,

    /// List round-robin construction: distributes elements evenly across entities and validates the
    /// list construction hook surface before phase build.
    ListRoundRobin,

    /// List cheapest insertion: inserts each element at the score-minimizing position and validates
    /// the list construction hook surface before phase build.
    ListCheapestInsertion,

    /// List regret insertion: inserts elements in order of highest placement regret and validates
    /// the list construction hook surface before phase build.
    ListRegretInsertion,

    /// List Clarke-Wright savings: greedy route merging by savings value; requires the declared
    /// owner-aware route hooks and validates them before phase build.
    ListClarkeWright,

    /// List k-opt: per-route k-opt polishing (k=2 is exact 2-opt); requires the declared
    /// owner-aware route hooks and validates them before phase build.
    ListKOpt,
}

/// Local search type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalSearchType {
    /// Standard acceptor/forager local search.
    #[default]
    AcceptorForager,

    /// Variable Neighborhood Descent over ordered neighborhoods.
    VariableNeighborhoodDescent,
}

/// Local search configuration.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct LocalSearchConfig {
    /// Local-search scheduling policy. A phase overrides the solver; omission preserves static traversal unless inherited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_policy: Option<crate::SearchPolicy>,
    /// Local search type.
    #[serde(default)]
    pub local_search_type: LocalSearchType,

    /// Acceptor configuration.
    pub acceptor: Option<AcceptorConfig>,

    /// Forager configuration.
    pub forager: Option<ForagerConfig>,

    /// Selection among equally scored accepted candidates; under
    /// `variable_neighborhood_descent`, among equally scored best improving
    /// moves of a neighborhood.
    #[serde(default)]
    pub score_tie_break: ScoreTieBreak,

    /// Move selector configuration.
    pub move_selector: Option<MoveSelectorConfig>,

    /// Ordered neighborhood selectors for Variable Neighborhood Descent.
    #[serde(default)]
    pub neighborhoods: Vec<MoveSelectorConfig>,

    /// Phase termination configuration.
    pub termination: Option<TerminationConfig>,
}

/// Partitioned search configuration.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct PartitionedSearchConfig {
    /// Name of the partitioner the search declaration registered with
    /// `SearchBuilder::partitioner`.
    pub partitioner: Option<String>,

    /// Threads solving the partitions: `auto` runs one per partition up to the
    /// available CPU cores and the partitioner's recommended partition count,
    /// `none` runs one, and `{ count = n }` at most `n`.
    #[serde(default)]
    pub thread_count: MoveThreadCount,

    /// Whether to log partition progress.
    #[serde(default)]
    pub log_progress: bool,

    /// The phases each partition is solved with, compiled like the solver's
    /// `phases`; empty runs the default phases.
    #[serde(default)]
    pub child_phases: Vec<PhaseConfig>,

    /// The phase's termination: the time limit, counted from the phase's
    /// start, bounds all partitions and the step count limit each
    /// partition's solve. Limits on the merged solution's score are
    /// rejected.
    pub termination: Option<TerminationConfig>,
}

/// Custom phase configuration.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct CustomPhaseConfig {
    /// Compile-time registered custom phase name.
    pub name: String,
}
