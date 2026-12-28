# solverforge-config WIREFRAME

Serde-based configuration system for loading solver settings from TOML files.

**Location:** `crates/solverforge-config/`
**Workspace Release:** `0.32.2`

## Dependencies

- `serde` (workspace) — Serialization/deserialization
- `toml` (workspace) — TOML parsing
- `thiserror` (workspace) — Error derivation

## File Map

```
src/
├── lib.rs           — Private module declarations and crate-root re-exports
├── acceptor.rs      — AcceptorConfig and acceptor-specific config structs
├── director.rs      — DirectorConfig
├── error.rs         — ConfigError
├── forager.rs       — ForagerConfig, AcceptedCountForagerConfig, and ScoreTieBreak
├── move_selector.rs — MoveSelectorConfig, VariableTargetConfig, SelectionOrder, and shared selector defaults
├── move_selector/composite.rs — Limited, union (order/weighting), cartesian, and conflict-repair selector config structs
├── move_selector/list.rs — List-variable selector config structs (list change through list ruin) and ListRuinSourceStrategy
├── move_selector/scalar.rs — Scalar selector config structs (change through grouped scalar) and RecreateHeuristicType
├── phase.rs         — PhaseConfig plus construction/local-search/partitioned/custom configs
├── solver_config.rs — SolverConfig, bounded candidate-trace config, canonical provenance serialization, overrides, and environment/thread settings
├── termination.rs   — TerminationConfig
└── tests.rs         — Test module root
    └── tests/*.rs   — Unit tests for TOML parsing, selector config, and roundtrips
```

## Public Re-exports (lib.rs)

Implementation is split by configuration family. The modules stay private, and
`lib.rs` re-exports the public structs and enums listed below at crate root.

## Error Type

### `ConfigError`

```rust
pub enum ConfigError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    Invalid(String),
}
```

Derives: `Debug`, `Error` (thiserror).

## Public Structs

### `SolverConfig`

Top-level solver configuration. Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default | Note |
|-------|------|---------|------|
| `search_policy` | `Option<SearchPolicy>` | `None` | `Static` or `Adaptive`; inherited by local search |
| `environment_mode` | `EnvironmentMode` | `NonReproducible` | `#[serde(default)]` |
| `random_seed` | `Option<u64>` | `None` | Read through `resolved_random_seed()` |
| `move_thread_count` | `MoveThreadCount` | `Auto` | `#[serde(default)]` |
| `termination` | `Option<TerminationConfig>` | `None` | |
| `score_director` | `Option<DirectorConfig>` | `None` | Omitted: the `constraints` provider, snapshot analysis enabled |
| `phases` | `Vec<PhaseConfig>` | `[]` | `#[serde(default)]` |
| `candidate_trace` | `Option<CandidateTraceConfig>` | `None` | Opt-in bounded candidate-pull diagnostics |

**Methods:**

| Method | Signature | Note |
|--------|-----------|------|
| `new` | `fn() -> Self` | Alias for `Default::default()` |
| `constraint_provider` | `fn(&self) -> Option<&str>` | `score_director.constraint_provider`; `None` selects `constraints` |
| `constraint_match_enabled` | `fn(&self) -> bool` | `score_director.constraint_match_enabled`; `true` when omitted |
| `with_override` | `fn(self, overrides: &SolverConfigOverride) -> Self` | Each field the override sets replaces the configured one |
| `resolved_random_seed` | `fn(&self) -> Option<u64>` | `random_seed`, or `REPRODUCIBLE_RANDOM_SEED` when omitted outside `NonReproducible`; `None` seeds from the operating system. Every seed consumer reads this |
| `load` | `fn(path: impl AsRef<Path>) -> Result<Self, ConfigError>` | Delegates to `from_toml_file` |
| `from_toml_file` | `fn(path: impl AsRef<Path>) -> Result<Self, ConfigError>` | Reads file, parses TOML |
| `from_toml_str` | `fn(s: &str) -> Result<Self, ConfigError>` | Parses TOML string |
| `with_termination_seconds` | `fn(self, seconds: u64) -> Self` | Builder: sets seconds_spent_limit |
| `with_random_seed` | `fn(self, seed: u64) -> Self` | Builder: sets random_seed |
| `with_phase` | `fn(self, phase: PhaseConfig) -> Self` | Builder: appends phase |
| `canonical_toml` | `fn(&self) -> String` | Complete deterministic serde representation for diagnostic provenance |
| `canonical_phase_toml` | `fn(phase: &PhaseConfig) -> String` | Canonical one-phase solver document |
| `time_limit` | `fn(&self) -> Option<Duration>` | Convenience: delegates to termination |

### `CandidateTraceConfig`

Opt-in bounded candidate-pull tracing. Derives:
`Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize`.

| Field | Type | Note |
|-------|------|------|
| `max_entries` | `NonZeroUsize` | Zero is rejected during deserialization |

Constructor: `const fn new(max_entries: NonZeroUsize) -> Self`.

### `TerminationConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

Every configured criterion applies, combined with OR, at solver and phase
level alike: the solve or phase stops at whichever is reached first. Nothing is
added that is not configured; a score or work criterion without a time limit
runs without a time limit.

| Field | Type | Note |
|-------|------|------|
| `seconds_spent_limit` | `Option<u64>` | Max seconds |
| `minutes_spent_limit` | `Option<u64>` | Max minutes |
| `best_score_limit` | `Option<String>` | Target score as string (e.g., `"0hard/0soft"`), met only once all required work is assigned; a value that does not parse as the model's score fails the solve with a `Failed` event naming the key |
| `step_count_limit` | `Option<u64>` | Max steps |
| `unimproved_step_count_limit` | `Option<u64>` | Max unimproved steps |
| `unimproved_seconds_spent_limit` | `Option<u64>` | Max seconds without improvement |

**Methods:**

| Method | Signature | Note |
|--------|-----------|------|
| `time_limit` | `fn(&self) -> Option<Duration>` | Seconds + minutes × 60, saturating at `Duration::MAX`; `None` only when neither is set, so `0` is a zero limit |
| `unimproved_time_limit` | `fn(&self) -> Option<Duration>` | Maps unimproved seconds to Duration |

### `DirectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize`; `Default` is implemented by hand (`constraint_match_enabled = true`).

| Field | Type | Note |
|-------|------|------|
| `constraint_provider` | `Option<String>` | Constraint provider the solve scores with: a `constraints` or `constraint_provider` path as written in `#[planning_solution]`. Omitted: `constraints`. Unknown: the solve fails before it starts |
| `constraint_match_enabled` | `bool` | Default: `true`. `false` makes `SolverManager::analyze_snapshot` fail for the job |

### `ConstructionHeuristicConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `construction_heuristic_type` | `ConstructionHeuristicType` | `FirstFit` |
| `construction_obligation` | `ConstructionObligation` | `PreserveUnassigned`; scalar heuristics only, list heuristics reject any other value |
| `target` | `VariableTargetConfig` | empty target |
| `k` | `usize` | `2`; valid: `2..=5` for `ListKOpt`, which polishes each route with k-opt; other heuristics do not use it and reject any value but `2` |
| `value_candidate_limit` | `Option<usize>` | `None`; valid: `>= 1` when set; scalar heuristics only, list heuristics reject it |
| `group_name` | `Option<String>` | `None` |
| `group_candidate_limit` | `Option<usize>` | `None`; valid: `>= 1` when set; requires `group_name`; list heuristics reject it |
| `savings_neighbors` | `Option<NonZeroU32>` | `None` (every pair scored); `0` does not parse; `ListClarkeWright` only, which then scores a pair only when one element is among the other's `savings_neighbors` nearest; other heuristics reject it |
| `max_member_distance` | `Option<NonZeroU8>` | `None` (every placement); `0` does not parse; `ListCheapestInsertion` and `ListRegretInsertion` on a list with element groups only, capping the positions from one member of a jointly placed group to the next (`1` keeps members adjacent); other heuristics and lists without groups reject it |
| `max_group_owners` | `Option<NonZeroU8>` | `None` (every allowed owner); `0` does not parse; same heuristics and lists as `max_member_distance`, trying every placement of a group only on that many owners, best contiguous fit first |
| `termination` | `Option<TerminationConfig>` | `None` |

`target` is flattened in serde, so configuration files still use top-level
`entity_class = "..."` and `variable_name = "..."` keys when targeting one
planning variable family.

List construction uses the model's plain `construction_element_order_key`
list-variable hook when that hook is attached through existing list metadata and
slots. Variables without the hook keep element source order; there is no extra
config enum, trait, or selector interface for this behavior.

`construction_obligation` controls nullable scalar construction and required
assignment-backed scalar construction. The default `preserve_unassigned` allows
an optional scalar slot to remain unassigned when the current unassigned state
is legal. `assign_when_candidate_exists` forces construction to assign a doable
candidate when one exists, even if the unassigned baseline scores better.

`group_name` selects a named model-provided `ScalarGroup`. Candidate-backed
grouped construction evaluates and applies each candidate's scalar edits
atomically; assignment-backed construction generates stock nullable scalar
assignment candidates and routes them through the same grouped selection
engine. Config limits override model-owned `ScalarGroup::with_limits` values;
model-owned values apply when config omits the field. `group_candidate_limit`
is construction-only: it is passed through in the effective grouped limits and
caps normalized candidates after framework legality, duplicate, frontier, and
no-op filtering. Grouped local-search selectors do not use
`group_candidate_limit`; they use config `max_moves_per_step` first and then
fall back to model-owned `ScalarGroup::with_limits` values for the total move
cap.

When a scalar target belongs to an assignment-backed `ScalarGroup`, runtime
construction rejects explicit scalar construction targets that omit the owning
`group_name`. Use grouped scalar construction for assignment-owned scalar
slots; generic scalar construction remains single-slot and only covers
non-assignment-owned scalar variables.

### `LocalSearchConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `search_policy` | `Option<SearchPolicy>` (overrides the solver) |
| `local_search_type` | `LocalSearchType` |
| `acceptor` | `Option<AcceptorConfig>` |
| `forager` | `Option<ForagerConfig>` |
| `score_tie_break` | `ScoreTieBreak` |
| `move_selector` | `Option<MoveSelectorConfig>` |
| `neighborhoods` | `Vec<MoveSelectorConfig>` |
| `termination` | `Option<TerminationConfig>` |

`local_search_type` defaults to `AcceptorForager`. `AcceptorForager` uses
`acceptor`, `forager`, and `move_selector`, and rejects `neighborhoods`.
`VariableNeighborhoodDescent` uses ordered `neighborhoods`, and rejects
`acceptor`, `forager`, and `move_selector`.

When `phases` is omitted, the solver runtime uses the canonical model-aware
default profile: construction, then the default local search when the top-level
`termination` has an effective limit. Without one the profile is construction
only, because that local search would never end.
When only `move_selector` is omitted for an explicit `AcceptorForager` local
search phase, the canonical runtime resolves model-aware selector defaults from
declared runtime capabilities. Nearby scalar
change/swap selectors are used before plain scalar fallback selectors when the
model declares nearby hooks, and plain scalar fallback remains present for every
non-assignment-owned scalar slot. Scalar groups add grouped-scalar selectors. List
slots use precedence plus permutation when the full precedence move bundle is
available; nearby list change, plus nearby list swap when set access exists,
when cross-position distance is available; plain change, plus plain swap when
set access exists, without that metric; capability-gated sublist and reverse
moves; nearby or unbounded k-opt according to intra-position distance; and list
ruin.
Conflict repair selectors are added only when repair providers are registered.
Assignment-owned scalar variables stay on their grouped scalar selector path:
plain scalar selector defaults and conflict-repair defaults exclude them.
Omitted acceptor and forager settings are selected by the same model-aware
profile. Explicit `acceptor`, `forager`, `move_selector`, and VND
`neighborhoods` remain exact user-owned configuration.

`score_tie_break` defaults to `ScoreTieBreak::Random`, which uses the seeded
step stream for reservoir tie selection. `ScoreTieBreak::First` keeps the first
equally scored accepted candidate. Variable neighborhood descent applies the
same rule to equally scored best improving moves of a neighborhood.

### `VariableTargetConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq`.

| Field | Type |
|-------|------|
| `entity_class` | `Option<String>` |
| `variable_name` | `Option<String>` |

### `ForagerConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Tagged `#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]`.

| Variant | Payload | Note |
|---------|---------|------|
| `AcceptedCount` | `AcceptedCountForagerConfig` | Stop after `limit` accepted moves and pick the best among them |
| `BestScore {}` | — | Evaluate the full neighborhood and pick the best accepted move |
| `FirstAccepted {}` | — | Stop on the first accepted move |
| `FirstBestScoreImproving {}` | — | Stop on the first move improving the phase-best score |
| `FirstLastStepScoreImproving {}` | — | Stop on the first move improving the previous step score |

The payload-free variants are empty struct variants so that a key next to
their `type` is rejected like any other unknown key.

### `AcceptedCountForagerConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `limit` | `Option<usize>` | `None` |

The accepted-count forager stops the current step after collecting `limit`
accepted moves, then selects the best candidate among that step horizon.
Use `BestScore` for a full-neighborhood greedy scan.

### `TabuSearchConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `entity_tabu_size` | `Option<usize>` |
| `value_tabu_size` | `Option<usize>` |
| `move_tabu_size` | `Option<usize>` |
| `undo_move_tabu_size` | `Option<usize>` |
| `aspiration_enabled` | `Option<bool>` |

Normalization notes:
- `acceptor = { type = "tabu_search" }` normalizes to move-tabu-only with `move_tabu_size = 10` and `aspiration_enabled = true`.
- Any explicit `*_tabu_size = 0` is rejected during solver build.

### `StepCountingHillClimbingConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `step_count_limit` | `Option<u64>` |

### `SimulatedAnnealingConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `level_temperatures` | `Option<Vec<f64>>` |
| `decay_rate` | `Option<f64>` |
| `hill_climbing_temperature` | `Option<f64>` |
| `hard_regression_policy` | `Option<HardRegressionPolicyConfig>` |
| `calibration` | `Option<SimulatedAnnealingCalibrationConfig>` |

### `HardRegressionPolicyConfig`

Enum: `TemperatureControlled` (default), `NeverAcceptHardRegression`.

### `SimulatedAnnealingCalibrationConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `sample_size` | `Option<usize>` |
| `target_acceptance_probability` | `Option<f64>` |
| `fallback_temperature` | `Option<f64>` |

### `LateAcceptanceConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `late_acceptance_size` | `Option<usize>` |

### `DiversifiedLateAcceptanceConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `late_acceptance_size` | `Option<usize>` |

### `GreatDelugeConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `water_level_increase_ratio` | `Option<f64>` |

### Common leaf-selector fields and ordering

Every non-composite leaf configuration from `ChangeMoveConfig` through
`CompoundConflictRepairMoveSelectorConfig` has these public Rust fields in
addition to the family-specific fields shown below:

| Field | Type | Default | Note |
|-------|------|---------|------|
| `selection_order` | `Option<SelectionOrder>` | `None` | The runtime supplies the surrounding default (`Random` for omitted local search) |
| `selection_metric` | `Option<String>` | `None` | Required for `Sorted` and `Probabilistic`; rejected for other orders |

Target-bearing leaf structs store `target: VariableTargetConfig`. That field is
`#[serde(flatten)]`, so the tables below spell out its serialized
`entity_class` and `variable_name` keys even though Rust callers access one
`target` field. `GroupedScalarMoveSelectorConfig` and the two conflict-repair
leaf configs do not have a variable target.

`SelectionOrder` variants are `Original` (default), `Random`, `Shuffled`,
`Sorted`, and `Probabilistic`. `is_random()` identifies the seeded random
families; `requires_complete_stream()` is true for sorted and probabilistic
ordering. `MoveSelectorConfig::selection_order()` and
`MoveSelectorConfig::selection_metric()` expose the leaf values and return
`None` for limited, union, and cartesian composites.

### Numeric selector and construction values

Compiling a `SolverConfig` into the runtime graph checks every numeric
move-selector and construction-phase value against the domain its cursor or
phase can use, in every phase including partitioned `child_phases` and in
nested `limited_neighborhood`, union, and cartesian children. A value outside
its domain fails the solve before any phase runs with one `Failed` event whose
message names the key path, for example
`phases[1].local_search.move_selector.selectors[0].min_sublist_size` or
`phases[0].construction.value_candidate_limit`. The valid range of each field
is listed in its table below. Counts and limits that would leave the selector
or the construction phase without a candidate must be at least `1`; a minimum
must not exceed its maximum. `0/0` sub-pillar sizes keep their meaning (full
pillars only), and k-opt `max_nearby = 0` keeps full enumeration.

### `ChangeMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `value_candidate_limit` | `Option<usize>`; valid: `>= 1` when set |
| `entity_class` | `Option<String>` |
| `variable_name` | `Option<String>` |

### `SwapMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `entity_class` | `Option<String>` |
| `variable_name` | `Option<String>` |

### `ListChangeMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Note |
|-------|------|------|
| `entity_class` | `Option<String>` | Filter by entity class |
| `variable_name` | `Option<String>` | Filter by list variable name |

### `NearbyListChangeMoveConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default` (max_nearby = 10).

| Field | Type | Default |
|-------|------|---------|
| `max_nearby` | `usize` | `10`; valid: `>= 1` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `ListSwapMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `entity_class` | `Option<String>` |
| `variable_name` | `Option<String>` |

### `ListPermuteMoveConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `min_window_size` | `usize` | `2`; valid: `2..=max_window_size` |
| `max_window_size` | `usize` | `5`; valid: `min_window_size..=8` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

`list_permute_move_selector` permutes one contiguous window within a list. It
is a concrete list move family with normal cursor generation, tabu metadata,
and undo handling.

### `ListPrecedenceMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `entity_class` | `Option<String>` |
| `variable_name` | `Option<String>` |

`list_precedence_move_selector` targets list variables that expose plain
precedence hooks through existing list-slot metadata. It streams critical-path
list moves for generic precedence makespan models and does not introduce a new
trait or benchmark-specific selector layer.

### `NearbyListSwapMoveConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default` (max_nearby = 10).

| Field | Type | Default |
|-------|------|---------|
| `max_nearby` | `usize` | `10`; valid: `>= 1` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `SublistChangeMoveConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `min_sublist_size` | `usize` | `1`; valid: `1..=max_sublist_size` |
| `max_sublist_size` | `usize` | `3`; valid: `>= min_sublist_size` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `SublistSwapMoveConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `min_sublist_size` | `usize` | `1`; valid: `1..=max_sublist_size` |
| `max_sublist_size` | `usize` | `3`; valid: `>= min_sublist_size` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `ListReverseMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `entity_class` | `Option<String>` |
| `variable_name` | `Option<String>` |

### `NearbyChangeMoveConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `max_nearby` | `usize` | `10`; valid: `>= 1` |
| `value_candidate_limit` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `NearbySwapMoveConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `max_nearby` | `usize` | `10`; valid: `>= 1` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `PillarChangeMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `minimum_sub_pillar_size` | `usize` | `0` (`0/0` means full pillars only); valid: `0/0`, or `1..=maximum_sub_pillar_size` |
| `maximum_sub_pillar_size` | `usize` | `0` (`0/0` means full pillars only); valid: `0/0`, or `>= minimum_sub_pillar_size` |
| `value_candidate_limit` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `PillarSwapMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `minimum_sub_pillar_size` | `usize` | `0` (`0/0` means full pillars only); valid: `0/0`, or `1..=maximum_sub_pillar_size` |
| `maximum_sub_pillar_size` | `usize` | `0` (`0/0` means full pillars only); valid: `0/0`, or `>= minimum_sub_pillar_size` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `KOptMoveSelectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `k` | `usize` | `3`; valid: `2..=5` |
| `min_segment_len` | `usize` | `1`; valid: `>= 1` |
| `max_nearby` | `usize` | `0` (full enumeration; >0 enables distance-pruned nearby k-opt selection); valid: any |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `ListRuinMoveSelectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `min_ruin_count` | `usize` | `2`; valid: `1..=max_ruin_count` |
| `max_ruin_count` | `usize` | `5`; valid: `>= min_ruin_count` |
| `moves_per_step` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `max_source_list_len` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `skip_empty_destinations` | `bool` | `false` |
| `source_strategy` | `ListRuinSourceStrategy` | `Random` |
| `max_source_routes` | `Option<NonZeroU8>` | `None` (`2` with `Contiguous`); `0` does not parse; rejected with `Random`; above `1` requires a cross-position distance meter |
| `max_member_distance` | `Option<NonZeroU8>` | `None` (every placement); `0` does not parse; with element groups, most positions from one member of a jointly recreated group to the next |
| `max_group_owners` | `Option<NonZeroU8>` | `None` (every allowed owner); `0` does not parse; with element groups, owners tried per recreated group, best contiguous fit first |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

Either group bound requires a targeted list variable with `element_group_fn`.

### `ListRuinSourceStrategy`

Enum: `Random` (default) draws positions at random from one list.
`Contiguous` removes consecutive positions around a random seed and around the
seed's nearest position on up to `max_source_routes - 1` other lists; a segment
never crosses a position without a legal destination, and `min_ruin_count` /
`max_ruin_count` bound the whole move. With element groups each ruined element
still takes its whole group along, as with `Random`.

### `ListGroupChangeMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `selection_order` | `Option<SelectionOrder>` | `None` |
| `max_member_distance` | `Option<NonZeroU8>` | `None` (every placement); `0` does not parse |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

`list_group_change_move_selector` moves a whole element group, keeping its
members' order, to positions of one owner. It requires a list variable with
`element_group_fn`.

### `ListGroupSwapMoveConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `selection_order` | `Option<SelectionOrder>` | `None` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

`list_group_swap_move_selector` exchanges two element groups of the same size
on different owners, member slot for member slot. It requires a list variable
with `element_group_fn`.

### `RecreateHeuristicType`

Enum: `FirstFit` (default), `CheapestInsertion`.

### `RuinRecreateMoveSelectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `min_ruin_count` | `usize` | `2`; valid: `1..=max_ruin_count` |
| `max_ruin_count` | `usize` | `5`; valid: `>= min_ruin_count` |
| `moves_per_step` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `value_candidate_limit` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `recreate_heuristic_type` | `RecreateHeuristicType` | `FirstFit` |
| `entity_class` | `Option<String>` | `None` |
| `variable_name` | `Option<String>` | `None` |

### `GroupedScalarMoveSelectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize, PartialEq, Eq`.

| Field | Type | Default |
|-------|------|---------|
| `group_name` | `String` | required |
| `value_candidate_limit` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `max_moves_per_step` | `Option<usize>` | `None`; valid: `>= 1` when set |
| `require_hard_improvement` | `bool` | `false` |

`value_candidate_limit` is provider-defined per assignment or value-source
work, while `max_moves_per_step` caps the total grouped local-search moves
generated for one selector step. Config values override model-owned
`ScalarGroup::with_limits` values for `value_candidate_limit` and
`max_moves_per_step`; model-owned limits apply when config omits them. When
`require_hard_improvement` is true, each emitted grouped compound move carries
the shared hard-improvement gate used by compound repair and cartesian moves.

Assignment-backed `grouped_scalar_move_selector` emits compound scalar
assignment moves from a named scalar group. It tries unassigned required
entities first, then capacity conflicts, bounded reassignments, and bounded
sequence/position rematches. When `require_hard_improvement` is true, emitted
moves carry the same hard-improvement gate used by other compound repair
selectors.

### `LimitedNeighborhoodConfig`

Derives: `Debug, Clone, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `selected_count_limit` | `usize` |; valid: `>= 1` |
| `selector` | `Box<MoveSelectorConfig>` | |

### `UnionMoveSelectorConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `selection_order` | `Option<UnionSelectionOrder>` | `None` resolves to `StratifiedRandom` |
| `weighting` | `Option<UnionWeighting>` | `None` resolves to `Equal` |
| `weights` | `Vec<u64>` | `[]` |
| `selectors` | `Vec<MoveSelectorConfig>` |

### `UnionSelectionOrder`

Enum: `Sequential`, `RoundRobin`, `RotatingRoundRobin`, `Random`, and
`StratifiedRandom` (default).

### `UnionWeighting`

Enum: `Equal` (default), `Fixed`, and `CandidateCount`. `Fixed` consumes the
explicit `weights` vector; a zero weight disables its child (never opened, not
counted in the union size), and at least one weight must be positive; `CandidateCount` derives scheduling weight from the
children's declared candidate counts.

### `CartesianProductConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `require_hard_improvement` | `bool` |
| `selectors` | `Vec<MoveSelectorConfig>` |

Runtime note: cartesian selectors compose children in selector order. The left
child is previewed first, the right child is opened against that preview state,
and the runtime rejects left-child previews that require full score evaluation.
When `require_hard_improvement` is true, the composed candidate carries the
same hard-improvement gate used by compound repair moves.

### `ConflictRepairMoveSelectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize, PartialEq, Eq`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `constraints` | `Vec<String>` | `[]` |
| `max_matches_per_step` | `usize` | `16`; valid: `>= 1` |
| `max_repairs_per_match` | `usize` | `32`; valid: `>= 1` |
| `max_moves_per_step` | `usize` | `256`; valid: `>= 1` |
| `require_hard_improvement` | `bool` | `false` |
| `include_soft_matches` | `bool` | `false` |

Runtime note: configured constraints must match scoring constraint metadata
before providers are invoked. With `include_soft_matches = false`, non-hard
scoring constraints are rejected; setting it to `true` explicitly allows soft
repair providers. Conflict repair moves operate only on
non-assignment-owned scalar variables; assignment-backed scalar slots must be
repaired through their owning grouped scalar selector.

### `CompoundConflictRepairMoveSelectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize, PartialEq, Eq`. Manual `Default`.

| Field | Type | Default |
|-------|------|---------|
| `constraints` | `Vec<String>` | `[]` |
| `max_matches_per_step` | `usize` | `16`; valid: `>= 1` |
| `max_repairs_per_match` | `usize` | `32`; valid: `>= 1` |
| `max_moves_per_step` | `usize` | `256`; valid: `>= 1` |
| `require_hard_improvement` | `bool` | `true` |
| `include_soft_matches` | `bool` | `false` |

### `PartitionedSearchConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type | Default |
|-------|------|---------|
| `partitioner` | `Option<String>` | `None`; required: the name registered with `SearchBuilder::partitioner` |
| `thread_count` | `MoveThreadCount` | `Auto` |
| `log_progress` | `bool` | `false`; logs the phase's start and end |
| `child_phases` | `Vec<PhaseConfig>` | `[]`; the phases each partition is solved with, compiled like `phases`; empty runs the default phases |
| `termination` | `Option<TerminationConfig>` | `None`; the time limit, from the phase's start, bounds all partitions and the step count limit each partition's solve; reaching one ends the phase with the partitions merged. `best_score_limit` and the unimproved limits are rejected |

### `CustomPhaseConfig`

Derives: `Debug, Clone, Default, Deserialize, Serialize`.

| Field | Type |
|-------|------|
| `name` | `String` |

`name` selects a custom phase that was compiled into the solution through its
typed `search = "path::to::search"` function. Missing `name` is a TOML parse
error. SolverForge does not load arbitrary runtime classes or maintain a
string-to-erased-plugin registry.

### `SolverConfigOverride`

Derives: `Debug, Clone, Default`. **Not** serde — runtime-only. Applied with
`SolverConfig::with_override`.

| Field | Type | Note |
|-------|------|------|
| `termination` | `Option<TerminationConfig>` | When set, replaces the solver-level `termination`; phase terminations are unchanged |

**Methods:**

| Method | Signature |
|--------|-----------|
| `with_termination` | `fn(termination: TerminationConfig) -> Self` |

## Public Enums

### `EnvironmentMode`

Derives: `Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize`. Tagged `#[serde(rename_all = "snake_case")]`.

| Variant | Note |
|---------|------|
| `NonReproducible` | **Default.** No checks; without `random_seed` each run seeds itself from the operating system |
| `Reproducible` | No checks; without `random_seed` the solve uses `REPRODUCIBLE_RANDOM_SEED`, so step- or move-bounded runs repeat exactly |
| `FastAssert` | As `Reproducible`, plus every committed step and best-solution update is checked against a fresh score (panics on drift) |
| `FullAssert` | As `FastAssert`, plus every score-director calculation, including each evaluated move on the main director and on evaluator replicas |

| Method | Signature | Note |
|--------|-----------|------|
| `asserts_steps` | `const fn(self) -> bool` | `FastAssert` and `FullAssert` |
| `asserts_every_score_calculation` | `const fn(self) -> bool` | `FullAssert` |

### `REPRODUCIBLE_RANDOM_SEED`

`pub const REPRODUCIBLE_RANDOM_SEED: u64 = 0` — the seed of a solve without
`random_seed` in every mode except `NonReproducible`.

### `MoveThreadCount`

Derives: `Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize`.

| Variant | Note |
|---------|------|
| `Auto` | **Default.** Per step, sequential or parallel windows from measured costs |
| `None` | Single-threaded |
| `Count(NonZeroUsize)` | Explicit count; `{ count = 0 }` is rejected when the configuration is read |

TOML: `move_thread_count = "auto"`, `"none"`, or `{ count = 4 }`.

`SolverConfig::move_thread_count` drives parallel evaluation in the compiled
runtime's acceptor-forager local search; `PartitionedSearchConfig::thread_count`
sizes partitioned search separately.

| `move_thread_count` | Acceptor-forager local search |
|---|---|
| `None` | sequential |
| `Auto` | up to `min(4, rayon::current_num_threads())` evaluators; each step runs sequentially or in parallel windows, whichever its measured trial time, the previous step's candidate count, the calibrated fork-join cost of one window and the last replica rebuild say is faster, switching after 8 consecutive steps favour the other mode; sequential on a one-thread pool |
| `Count(1)` | sequential |
| `Count(n >= 2)` | `min(n, rayon::current_num_threads(), 32)` evaluators: the main director plus that many minus one replicas; 32 is one full evaluation window |

Every policy reaches the sequential trajectory; `auto` changes speed only.
`rayon::current_num_threads()` is read when the local-search phase starts, on
the pool it solves in; compiling the configuration starts no thread pool.
`PartitionedSearchConfig::thread_count`: `auto` runs one thread per partition
up to the available CPU cores and the partitioner's recommended partition count, `none` one thread, `{ count = n }` at most `n`.

### `PhaseConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Tagged `#[serde(tag = "type", rename_all = "snake_case")]`.

| Variant | Payload |
|---------|---------|
| `ConstructionHeuristic` | `ConstructionHeuristicConfig` |
| `LocalSearch` | `LocalSearchConfig` |
| `PartitionedSearch` | `PartitionedSearchConfig` |
| `Custom` | `CustomPhaseConfig` |

### `LocalSearchType`

Derives: `Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize`.

| Variant | Note |
|---------|------|
| `AcceptorForager` | **Default.** Standard acceptor/forager local search |
| `VariableNeighborhoodDescent` | Ordered neighborhood descent configured through `neighborhoods` |

### `ScoreTieBreak`

Derives: `Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize`.

| Variant | Note |
|---------|------|
| `Random` | **Default.** Seeded reservoir selection among equal best scores |
| `First` | Retain the first equal best candidate |

### `ConstructionHeuristicType`

Derives: `Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize`.

| Variant | Note |
|---------|------|
| `FirstFit` | **Default.** Generic first-fit construction; scalar-only targets use the compiled graph's descriptor-placement schedule, while mixed or list-bearing targets use its global slot scan. List first fit honors fixed owners and prefers the first unpinned owner below its declared `first_fit_capacity`. Without a limit, generated lists may compare one alternate owner on a hard-score conflict |
| `FirstFitDecreasing` | Specialized scalar-only first fit by entity difficulty; validates `construction_entity_order_key` |
| `WeakestFit` | Specialized scalar-only weakest-fit heuristic; validates `construction_value_order_key` |
| `WeakestFitDecreasing` | Specialized scalar-only weakest-fit-by-difficulty heuristic; validates both scalar order-key hooks |
| `StrongestFit` | Specialized scalar-only strongest-fit heuristic; validates `construction_value_order_key` |
| `StrongestFitDecreasing` | Specialized scalar-only strongest-fit-by-difficulty heuristic; validates both scalar order-key hooks |
| `CheapestInsertion` | Generic best-score construction; scalar-only targets use the compiled graph's descriptor-placement schedule, while mixed or list-bearing targets use its global slot scan |
| `AllocateEntityFromQueue` | Specialized scalar-only queue-driven allocation; validates `construction_entity_order_key` |
| `AllocateToValueFromQueue` | Specialized scalar-only value-queue allocation; validates `construction_value_order_key` |
| `ListRoundRobin` | Specialized list-only even distribution; validates the targeted list variable exists before phase build |
| `ListCheapestInsertion` | Specialized list-only score-minimizing insertion; validates the targeted list variable exists before phase build |
| `ListRegretInsertion` | Specialized list-only highest-regret insertion; validates the targeted list variable exists before phase build |
| `ListClarkeWright` | Specialized list-only greedy route merging by savings; validates `route_hooks` for assignment and `savings_hooks` for construction depot, distance, and feasibility before phase build |
| `ListKOpt` | Specialized list-only per-route k-opt polishing (k=2 = 2-opt); validates `route_hooks` for route read/write, depot, and distance before phase build, and consumes route feasibility as the optional route-local commit gate |

When `group_name` is set, grouped scalar construction supports
`FirstFit`, `FirstFitDecreasing`, `CheapestInsertion`, `WeakestFit`,
`WeakestFitDecreasing`, `StrongestFit`, and `StrongestFitDecreasing`.
Candidate-backed groups provide ordering metadata on `ScalarCandidate` values.
Assignment-backed groups use `ScalarGroup::with_entity_order` for decreasing
variants and `ScalarGroup::with_value_order` for weakest/strongest variants;
missing required hooks are rejected before phase execution.
Grouped queue construction with `AllocateEntityFromQueue` or
`AllocateToValueFromQueue` is rejected until the grouped queue contract is
explicit.

### `ConstructionObligation`

Derives: `Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize`.

| Variant | Note |
|---------|------|
| `PreserveUnassigned` | **Default.** Nullable scalar construction may keep the current unassigned value when legal |
| `AssignWhenCandidateExists` | Nullable scalar construction and required scalar assignment construction must assign a doable candidate when one exists |

### `AcceptorConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Tagged `#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]`.

| Variant | Payload |
|---------|---------|
| `HillClimbing {}` | — (empty struct variant, so extra keys are rejected) |
| `TabuSearch` | `TabuSearchConfig` |
| `StepCountingHillClimbing` | `StepCountingHillClimbingConfig` |
| `SimulatedAnnealing` | `SimulatedAnnealingConfig` |
| `LateAcceptance` | `LateAcceptanceConfig` |
| `DiversifiedLateAcceptance` | `DiversifiedLateAcceptanceConfig` |
| `GreatDeluge` | `GreatDelugeConfig` |

### `MoveSelectorConfig`

Derives: `Debug, Clone, Deserialize, Serialize`. Tagged `#[serde(tag = "type", rename_all = "snake_case")]`.

| Variant | Payload |
|---------|---------|
| `ChangeMoveSelector` | `ChangeMoveConfig` |
| `SwapMoveSelector` | `SwapMoveConfig` |
| `NearbyChangeMoveSelector` | `NearbyChangeMoveConfig` |
| `NearbySwapMoveSelector` | `NearbySwapMoveConfig` |
| `PillarChangeMoveSelector` | `PillarChangeMoveConfig` |
| `PillarSwapMoveSelector` | `PillarSwapMoveConfig` |
| `RuinRecreateMoveSelector` | `RuinRecreateMoveSelectorConfig` |
| `GroupedScalarMoveSelector` | `GroupedScalarMoveSelectorConfig` |
| `ListChangeMoveSelector` | `ListChangeMoveConfig` |
| `NearbyListChangeMoveSelector` | `NearbyListChangeMoveConfig` |
| `ListSwapMoveSelector` | `ListSwapMoveConfig` |
| `ListPermuteMoveSelector` | `ListPermuteMoveConfig` |
| `ListPrecedenceMoveSelector` | `ListPrecedenceMoveConfig` |
| `NearbyListSwapMoveSelector` | `NearbyListSwapMoveConfig` |
| `SublistChangeMoveSelector` | `SublistChangeMoveConfig` |
| `SublistSwapMoveSelector` | `SublistSwapMoveConfig` |
| `ListReverseMoveSelector` | `ListReverseMoveConfig` |
| `KOptMoveSelector` | `KOptMoveSelectorConfig` |
| `ListRuinMoveSelector` | `ListRuinMoveSelectorConfig` |
| `ListGroupChangeMoveSelector` | `ListGroupChangeMoveConfig` |
| `ListGroupSwapMoveSelector` | `ListGroupSwapMoveConfig` |
| `ConflictRepairMoveSelector` | `ConflictRepairMoveSelectorConfig` |
| `CompoundConflictRepairMoveSelector` | `CompoundConflictRepairMoveSelectorConfig` |
| `LimitedNeighborhood` | `LimitedNeighborhoodConfig` |
| `UnionMoveSelector` | `UnionMoveSelectorConfig` |
| `CartesianProductMoveSelector` | `CartesianProductConfig` |

Decorator notes:
- `LimitedNeighborhood` wraps the child cursor at neighborhood construction time, so candidate generation stops at `selected_count_limit` while preserving the wrapped selector order.
- `CartesianProductMoveSelector` uses sequential preview, selector-order tabu ids, and selected-winner materialization rather than exposing an owned composite iterator.
- `ConflictRepairMoveSelector` validates configured constraint names and hardness through director constraint metadata before opening repair providers.
- Scalar `ChangeMoveSelector`, `NearbyChangeMoveSelector`, `PillarChangeMoveSelector`, and `RuinRecreateMoveSelector` accept `value_candidate_limit` for bounded scalar value candidate generation. Scalar `cheapest_insertion` requires either `candidate_values` on the model or this limit in config.

## Architectural Notes

- **Pure data crate.** No solver logic — only serde structs and parsing. Consumed by `solverforge-solver` which maps these configs to runtime phase/acceptor/forager/selector enums.
- **All serde `rename_all = "snake_case"`** for consistent TOML key naming.
- **Strict parsing.** Every deserialized struct, plus `AcceptorConfig` and `ForagerConfig`, carries `#[serde(deny_unknown_fields)]`: a misspelled or obsolete key fails `from_toml_*` with `ConfigError::Toml` naming the key instead of silently falling back to a default. `VariableTargetConfig` is the one exception because it is only ever `#[serde(flatten)]`ed into a strict parent, which rejects the leftover keys.
- **Internally-tagged enums** (`#[serde(tag = "type")]`) for `PhaseConfig`, `AcceptorConfig`, `MoveSelectorConfig` — the `type` field selects the variant.
- **`SolverConfigOverride` is not serde.** It exists for runtime termination overrides only: `SolverConfig::with_override`, and per retained job `SolverManager::solve_with_override`.
- **No traits defined.** This crate defines no traits — it is a config schema consumed by other crates.
- **Builder pattern** via `with_*` methods returning `Self` on `SolverConfig`.
