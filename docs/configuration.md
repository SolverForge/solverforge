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

A budget that expires before required assignments finish fails the solve. An invalid `best_score_limit` also fails. A valid one is met only by a solution with all required assignments; a partition of a `partitioned_search` phase does not check the solve's limit. Move and score-calculation counts are not `TerminationConfig` keys.

When a solve sets `best_score_limit`, an explicit local search inside a partition needs its own termination criterion or a time or step limit on the solve or an enclosing partitioned phase. Otherwise compilation fails: the solve can check its target only after the partitions merge. Strict hill climbing and variable neighborhood descent can stop at a local optimum and need no such limit.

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

Match the `reason` on a list slot to the Rust construction type:

| Slot declares | Construction | Reported `reason` |
|---|---|---|
| element groups (`element_group_fn`) | `ListCheapestInsertion` with `max_group_owners = 4` | `element_groups_declared` |
| savings hooks (`domain = "cvrp"` or `savings_hooks`) | `ListClarkeWright` | `savings_hooks_declared` |
| precedence, construction order and ownership | `ListRegretInsertion` | `precedence_construction_order_and_ownership_declared` |
| precedence and construction order | `ListRoundRobin` | `precedence_and_construction_order_declared` |
| none of these | `ListCheapestInsertion` | `no_specialized_list_policy_declared` |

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

#### Adaptive union scheduling

For Rust `UnionMoveSelectorConfig` literals, wrap explicit `selection_order` and `weighting` values in `Some(...)`. Use `None` or a default struct update to leave them unspecified. TOML keeps omitted fields absent on round-trip. The compiler resolves them to `stratified_random` and `equal`.

For manually built Rust `ListVariableSlot` instances, change the element argument of construction order, precedence and group callbacks from `V` to `&V`. For index-based models, use `|solution, &index|` or `|solution, &index, out|`. For Clarke-Wright, also set `with_savings_node_fn` to project the borrowed element to its route node. Generated model callbacks, dynamic bindings and TOML are unchanged.

Set `search_policy = "adaptive"` at the top level or on a local-search phase to let productive branches of a `stratified_random` union receive more turns. The phase setting takes precedence for that phase only. A top-level adaptive policy also prioritizes scarce required grouped assignments during construction. A local-search override does not change construction order. Set `search_policy = "static"` to keep the original schedule. Omitting both keeps existing behavior. Rust callers using exhaustive `SolverConfig` or `LocalSearchConfig` literals must add `search_policy: None` or use a default struct update.

For custom scores, adaptive search credits improvements using `Score::compare`.
Only override `Score::has_lexicographic_levels` to return true if the first
unequal indexed level always decides the comparison, with larger values winning.
That guarantee lets repair search distinguish improvements by priority.

With candidate tracing enabled, retrieve `get_telemetry_detail(job_id)` before
deleting the job. Call `search_choices()` on its candidate trace. The completion
event itself omits this detail.
Each `SearchChoiceOutcome` identifies a search invocation, selector node and lane,
so equal labels remain distinct. A move can pass through several nodes: compare
siblings rather than summing the tree. Each `SearchChoiceWork` counts logical
operations. Speculative pulls and work are separate. The final share is a pair
(weight, total) for the last active context, not the observed fraction of moves.
Repair and plateau counts use the context in which the winning move was chosen.
A return to feasibility counts as a restoration even when it earns no new
credit. Repeated fingerprints are hints: only available signatures participate,
and different moves can collide. These counts can overlap.
The context change count belongs to the whole search. Truncating the candidate
prefix does not truncate these totals. A problem change resets choice totals
and invocation numbers; the bounded pull prefix still covers the solve.
Learning also runs without tracing.

A random or shuffled assignment group can learn which move families to try even when it is the only selector. A union needs at least two enabled children with equal or fixed weights. Zero weights stay disabled. Candidate-count, ordered, and Cartesian-internal decisions stay static. An explicit adaptive request with no eligible decision fails compilation. Search learns from committed improvements and the work of consumed candidates; it does not change score comparison or guarantee a better solution.

On alternate committed generations, adaptive assignment reassignment tries one eligible row with a direct penalty first, then continues the ordinary order. The first guided opening indexes matching single-entity penalties. Subsequent openings revisit changed scalar rows. List edits or a replaced solution invalidate the index. Aggregate penalties do not identify individual rows. For consecutive runs and indexed presence, the gap-swap cursor can start with a penalized value when its entire assignment and all sequence points match the scoring group. Other values remain reachable.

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

| Area | What ships (selectors by their `type` key in `solver.toml`) |
|------|------------|
| Construction | `FirstFit` and `CheapestInsertion` through one compiled runtime graph: scalar-only targets use its descriptor-placement schedule, mixed and list-bearing targets its declaration-order global scan (generated list `FirstFit` can compare one alternate owner when no limit is declared; see [owner capacity](modeling.md#first-fit-capacity)). Specialized list phases: `ListRoundRobin`, `ListCheapestInsertion` and `ListRegretInsertion` (both placing element groups jointly), owner-aware `ListClarkeWright`, `ListKOpt` |
| Grouped scalar construction | Named `ScalarGroup` declarations, candidate-backed compound edits, assignment-backed nullable construction with required-slot handling, capacity repair and ordering hooks |
| Local search | `acceptor_forager` with Hill Climbing, Simulated Annealing (level-aware), Tabu Search, Late Acceptance, Great Deluge, Step Counting Hill Climbing or Diversified Late Acceptance; or `variable_neighborhood_descent` with ordered neighborhoods |
| Exhaustive search | Exact search over small finite scalar spaces |
| Partitioned search | Explicit user-defined decomposition with optional Rayon parallelism, see [Extend the solver](extend-solver.md#partitioned-search) |
| Scalar selectors | `change_move_selector`, `swap_move_selector`, `nearby_change_move_selector`, `nearby_swap_move_selector`, `pillar_change_move_selector`, `pillar_swap_move_selector`, `ruin_recreate_move_selector`, `grouped_scalar_move_selector`, `conflict_repair_move_selector`, `compound_conflict_repair_move_selector` |
| List selectors | `list_change_move_selector`, `nearby_list_change_move_selector`, `list_swap_move_selector`, `nearby_list_swap_move_selector`, `list_permute_move_selector`, `list_precedence_move_selector`, `sublist_change_move_selector`, `sublist_swap_move_selector`, `list_reverse_move_selector`, `k_opt_move_selector`, `list_ruin_move_selector`, `list_group_change_move_selector`, `list_group_swap_move_selector` |
| Composition | `union_move_selector`, `cartesian_product_move_selector`, `limited_neighborhood`; native and host-backed compound scalar moves; nearby selection for scalar and list neighborhoods |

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
