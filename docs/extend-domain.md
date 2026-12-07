# Extend the Domain

Use the scaffold as a thin starter, then model the real problem in your app.

## What belongs in the domain

- Add entities, problem facts, and planning variables for the real data shape.
- Use field metadata to model scalar variables and one or more independent
  list owners in the same project when needed.
- Scalar `#[planning_variable]` fields are candidate indexes and must be
  `Option<usize>`. Keep external IDs on problem facts or entities, and map them
  through the value range provider collection.
- Use `#[planning_list_variable(element_collection = "elements")]` when the
  solver decides both ownership and order. The owning entity stores a
  `Vec<usize>` of element indexes; list-aware construction and neighborhoods
  preserve the sequence representation. Configure inverse, index, previous,
  next, custom, cascading, or piggyback shadows when the application needs
  derived views of that list state. For example,
  `#[shadow_variable_updates(list_owner = "routes", index_field = "index")]`
  keeps an `Option<usize>` element field synchronized with its current list
  position.
- Keep `src/domain/mod.rs` as a `solverforge::planning_model!` manifest with
  `root = "src/domain"`, normal `mod name;` declarations, and the public
  exports for the model. Entity, fact, and solution files stay separate.
- Keep normal Rust module organization. SolverForge does not require entity
  modules to be declared before solution modules; scalar runtime metadata is
  generated from descriptor order and variable names, not expansion order. The
  compact scalar `variable_index` remains an internal getter/setter index.
- Public aliases are fine at the Rust boundary, including `type Alias = Type;`
  and `pub use module::Type as Alias;`. Solver configuration targets still use
  the canonical descriptor type name, not the alias used by a collection field.
- When a scalar variable will use nearby local-search selectors, declare the
  nearby candidate hook directly on that variable so the solver policy stays
  explicit and model-owned. Use `nearby_value_candidates` for nearby scalar
  change and `nearby_entity_candidates` for nearby scalar swap.
- `value_range_provider` defines the legal values of a scalar variable. Name a
  solution collection for one shared domain, or name a `Vec<usize>` field on
  the entity itself for a per-entity domain:

  ```rust
  #[planning_entity]
  pub struct Shift {
      #[planning_id]
      pub id: usize,
      /// Indexes into the solution's slot collection this shift may take.
      pub allowed_slots: Vec<usize>,
      #[planning_variable(value_range_provider = "allowed_slots", allows_unassigned = true)]
      pub slot: Option<usize>,
  }
  ```

  Every construction heuristic and every scalar move, including swap, nearby
  swap, and pillar swap, only assigns values from that per-entity domain. Use
  `#[planning_pin]`, not a one-value domain, for entities that must keep their
  input value.
- Use `candidate_values` when construction, scalar change, pillar change, or
  scalar ruin-recreate should consume an ordered bounded value neighborhood
  instead of the full legal domain. It is a search hint, not a restriction:
  swap, nearby swap, and pillar swap exchange current values and check them
  only against the legal domain, so an entity can receive a value that is
  outside its `candidate_values` but inside its `value_range_provider`. When
  some values are forbidden for an entity, express that in the legal domain
  above.
- When a scalar construction heuristic needs sorted entity or value order,
  declare that on the same `#[planning_variable]` with
  `construction_entity_order_key = "fn_name"` and/or
  `construction_value_order_key = "fn_name"`.
- Keep stock CVRP routing declarative with
  `#[planning_list_variable(element_collection = "...", domain = "cvrp")]`.
  The profile wires the stock route-local and Clarke-Wright construction hooks
  internally. Route-local phases use strict stock CVRP capacity and time-window
  feasibility, while Clarke-Wright construction uses relaxed savings
  feasibility so the score model can compare capacity, lateness, travel-time,
  and unassigned penalties after assignment.
- Omit `domain = "cvrp"` and use explicit `route_hooks = "path"` and
  `savings_hooks = "path"` only for custom routing domains or strict pruning
  policies. The route-local module must export `get`, `set`, `depot`,
  `distance`, and `feasible`; the savings module must export `depot`,
  `distance`, and `feasible`. Add
  `savings_metric_class_fn = "path::metric_class"` only when owners share
  construction depot and distance behavior. Clarke-Wright then computes
  savings once per class but still asks every owner whether a merged route is
  feasible. When the savings `feasible` hook reads only data the class shares,
  as the `domain = "cvrp"` profile's does, add
  `savings_feasible_shared_by_metric_class = true`: Clarke-Wright then asks
  one owner per class, and a merge trial costs the same however many owners a
  class holds. Add
  `savings_neighbors_fn = "path::neighbors"` to allow bounded savings
  (`savings_neighbors` in `solver.toml`): for an owner, element values and
  `k`, it appends each value's `min(k, len - 1)` nearest other values as
  indexes into the values, nearest first, ties by lower index.
  Ruin-and-recreate reads how the constraints couple edits to different
  lists from the constraints themselves: when every constraint scores rows of
  single entities (route distance, route load) or counts which values the
  lists hold (every element assigned once), it re-trials only the list its
  last placement changed instead of every list each round, and places exactly
  what the full rounds place. A constraint that compares lists with each
  other, such as a balance across routes, keeps the full rounds.
- Add derived fields, validation helpers, and sample data beside the domain
  model, not in the scaffold templates.

## Assignment-backed scalar groups

Use `#[planning_solution(scalar_groups = "scalar_groups")]` to register a
model-owned function returning `Vec<ScalarGroup<Schedule>>`. Declare an
assignment group with
`ScalarGroup::assignment("shift_assignment", Schedule::shifts().scalar("nurse_idx"))`.
Add `with_required_entity` to identify mandatory rows, `with_capacity_key` for
shared resource capacity, and ordering hooks when the construction heuristic
requires them. The complete implementation is in the
[minimal shift-scheduling model](../examples/minimal-shift-scheduling/src/domain/schedule.rs).

Field-level `allows_unassigned` permits a nullable scalar value; the assignment
group's required-row predicate separately determines which rows must be assigned
before publication. Assignment-owned variables use named grouped construction
and the configured `grouped_scalar_move_selector`, not generic scalar selectors.
Keeping an optional row unassigned completes that construction decision and
allows the pass to continue to later rows.

## Filter nullable scoring sources before equality joins

On the first unary keyed equality cross-join, put
`.filter(|row| row.assignment_idx.is_some())` before `.join(...)` on every unary
input whose unassigned rows should be excluded. Source membership then excludes
those rows before key extraction and pair creation, preserving original source
indexes and incremental membership transitions. A pair filter after `.join(...)`
does not prevent key extraction. This left-source pushdown is specific to that
equality dispatch, not comparison, composed-condition, predicate, or self-joins.
See [typed scoring extension guidance](extend-scoring.md) for the exact boundary.

## Choose the right hook

- Use `nearby_entity_distance_meter` or `nearby_value_distance_meter` only to
  rank or filter the bounded nearby candidates. A distance meter by itself does
  not bound candidate generation.
- Use `construction_entity_order_key` when construction must rank entities
  before generating placements.
- Use `construction_value_order_key` when construction must rank candidate
  values per entity, such as weakest-fit, strongest-fit, or queue-style
  allocation.
- Keep these separate. Nearby hooks guide local-search neighborhood shape;
  construction order keys guide construction-phase ordering and are not read by
  local-search scalar selectors.
- Use `search_entity_order_key = "fn_name"` and/or
  `search_value_order_key = "fn_name"` when local-search scalar change and
  swap should rank entities and values by predicted impact through guided
  enumeration: lower keys are tried first, equal keys keep the seeded-random
  order, and variables without the hooks keep the unguided walk. The model
  function signatures mirror construction keys:
  `fn(&S, &Entity) -> i64` and `fn(&S, &Entity, value: usize) -> i64`.

## When the scaffold is no longer enough

- Create app-specific modules for larger domain logic.
- Move example constraints and sample fixtures into the app once they stop being
  representative of the starter project.
- Keep the generated scaffold thin so it stays a starter, not the source of
  truth.

## Practical path

1. Keep the scaffolded project.
2. Add your real entities, facts, and variable declarations.
3. Replace example data and example constraints with production domain logic.
4. Split large domain code into app modules as it grows.
