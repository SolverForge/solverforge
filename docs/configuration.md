# Configuration

[Open the full chapter on solverforge.org](https://solverforge.org/docs/solverforge/solver/configuration/)

These small files and Rust calls exercise configuration loading. Treat the TOML fragments as separate examples.

## [Loading `solver.toml`](https://solverforge.org/docs/solverforge/solver/configuration/#loading-configuration)

```toml
[termination]
seconds_spent_limit = 30
unimproved_seconds_spent_limit = 5
step_count_limit = 10000
```

Parsing is strict. A misspelled or unknown key anywhere in the file (for
example `secnds_spent_limit`) fails with a `ConfigError::Toml` that names the
key. It is never silently ignored.

Load it yourself and handle the `Result`:

```rust
let config = SolverConfig::load("solver.toml")?;
```

Every configuration type is reachable as `solverforge::config::*`. To solve on
the calling thread with exactly that config, without a `SolverManager`:

```rust
let solved = plan.solve_with_config(config)?;
```

### [Config embedded in the model](https://solverforge.org/docs/solverforge/solver/configuration/#embedded-in-the-model)

Macro-generated retained solves (the `SolverManager` path) read configuration
only from `#[planning_solution(solver_toml = "...")]`. The file is embedded at
compile time, and the path is relative to the solution's source file. Without
`solver_toml` they start from `SolverConfig::default()`. Nothing is read from
the working directory. An embedded file that does not parse fails the job with
a `SolverEvent::Failed` whose error reads
`solver configuration invalid: TOML parse error ...`.

The solution module listed by `planning_model!` can add `config = "..."` to
adjust that base config per solution instead of replacing it:

```rust
#[planning_solution(
    constraints = "define_constraints",
    config = "solver_config_for_solution"
)]
pub struct Schedule {
    #[problem_fact_collection]
    pub nurses: Vec<Nurse>,

    #[planning_entity_collection]
    pub shifts: Vec<Shift>,

    pub time_limit_secs: u64,

    #[planning_score]
    pub score: Option<HardSoftScore>,
}

fn solver_config_for_solution(solution: &Schedule, config: SolverConfig) -> SolverConfig {
    config.with_termination_seconds(solution.time_limit_secs)
}
```

## [Termination is always binding](https://solverforge.org/docs/solverforge/solver/termination/)

A budget that expires before required assignments finish fails the solve. An invalid `best_score_limit` also fails. Move and score-calculation counts are not `TerminationConfig` keys.

## [Choosing a constraint set](https://solverforge.org/docs/solverforge/solver/settings/#score-director)

```toml
[score_director]
constraint_provider = "relaxed_constraints"
constraint_match_enabled = true
```

- Without `[score_director]`, the solve scores with `constraints`.
- A name that matches no declared provider fails the solve before it starts
  with `RuntimeBuildError::UnknownConstraintProvider`.
- `SolverManager::analyze_snapshot` analyzes a job's snapshots with the
  provider that job selected.
- `constraint_match_enabled = false` turns snapshot analysis off for the job;
  analysis then fails with `SolverManagerError::SnapshotAnalysisDisabled`.

## [What runs when you omit `phases`](https://solverforge.org/docs/solverforge/solver/phases/#omitted-phase-defaults)

### [Construction](https://solverforge.org/docs/solverforge/solver/construction/)

### [Local search](https://solverforge.org/docs/solverforge/solver/local-search/)

Leaf order is seeded `Random`. A single family uses `Sequential`; a
multi-family union uses `StratifiedRandom`, weighted by candidate cost: list
ruin and unbounded k-opt rebuild or scan whole routes per candidate, so they
draw weight 1 against 4 for every other family. They stay in the
neighborhood for diversification without taking an equal share of the step.
`telemetry.resolved_phase_plan` reports the weights as `weighting`.
`limited_neighborhood` remains the explicit cap for configured exhaustive
selectors.

### [Omitted and explicit components](https://solverforge.org/docs/solverforge/solver/phases/#resolved-phase-plan)

### [Variable Neighborhood Descent](https://solverforge.org/docs/solverforge/solver/phases/#variable-neighborhood-descent)

```toml
[[phases]]
type = "local_search"
local_search_type = "variable_neighborhood_descent"

[[phases.neighborhoods]]
type = "change_move_selector"
```

## [Available phases and moves](https://solverforge.org/docs/solverforge/solver/settings/)

### [Bounded Clarke-Wright savings](https://solverforge.org/docs/solverforge/solver/construction/#bounded-clarke-wright-savings)

```toml
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "list_clarke_wright"
savings_neighbors = 40
```

### [Element groups](https://solverforge.org/docs/solverforge/modeling/element-groups/)

```toml
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "list_regret_insertion"
max_member_distance = 5
max_group_owners = 6
```

### [List ruin recreate](https://solverforge.org/docs/solverforge/solver/list-move-selectors/#list-ruin)

### [Reversal-only trials](https://solverforge.org/docs/solverforge/solver/list-move-selectors/#list_reverse_move_selector)

### [Contiguous list ruin](https://solverforge.org/docs/solverforge/solver/list-move-selectors/#contiguous-ruin)

This fragment belongs inside a selector union.

```toml
[[phases.move_selector.selectors]]
type = "list_ruin_move_selector"
min_ruin_count = 4
max_ruin_count = 8
source_strategy = "contiguous"
max_source_routes = 2
```

Each move picks a random seed element, finds the element nearest to it on up
to `max_source_routes - 1` other lists, and grows a segment around each of
them until the move holds a ruin count between `min_ruin_count` and
`max_ruin_count`. With routes `A B C D` and `E F G H` and `C` close to `F`, one
move can remove `B C` and `F G`; recreate then places each of the four stops
on its own. A segment stops at an element that has no legal destination, and
recreate keeps every owner restriction. `max_source_routes` takes 1 to 255 and
defaults to 2; above 1 the list variable needs a cross-position distance meter.
The default `random` strategy and its seeded move order are unchanged.

## [Cargo features](https://solverforge.org/docs/solverforge/solver/console-and-logs/)

| Feature | Description |
|---------|-------------|
| `console` | Colored console output with progress tracking |
| `verbose-logging` | Console output at DEBUG level (implies `console`): construction and local-search progress, prompt first work, then about once a second during long phases |
| `serde` | Serialization support for score types |
