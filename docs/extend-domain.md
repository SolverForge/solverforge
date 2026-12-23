# Extend the Domain

[Open the full chapter on solverforge.org](https://solverforge.org/reference/extend-domain/)

Use the [shift scheduling example](../examples/minimal-shift-scheduling/) as a starting point for your own data.

## [What belongs in the domain](https://solverforge.org/reference/extend-domain/#choose-the-right-modeling-primitive)

A per-entity range stores candidate indexes into the solution collection. Use the canonical descriptor name for configuration targets even if the collection uses a Rust type alias.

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

## [Assignment-backed scalar groups](https://solverforge.org/reference/extend-domain/#assignment-backed-scalar-groups)

For the shift example, the selector is `ScalarGroup::assignment("shift_assignment", Schedule::shifts().scalar("nurse_idx"))`.

## [Filter nullable scoring sources before equality joins](https://solverforge.org/reference/extend-domain/#filter-nullable-sources-before-equality-joins)

On each nullable unary source, put `.filter(|row| row.assignment_idx.is_some())` before `.join(...)`.

## [Choose the right hook](https://solverforge.org/docs/solverforge/modeling/candidates-order-and-groups/)

For custom savings hooks, use `savings_metric_class_fn = "path::metric_class"` only for owners sharing depot and distance behavior. A shared metric alone still requires a feasibility check per owner. Set `savings_feasible_shared_by_metric_class = true` only if feasibility also depends exclusively on shared class data. Then one owner per class suffices. For `savings_neighbors_fn = "path::neighbors"`, append `min(k, len - 1)` other indexes per value, nearest first, breaking ties by lower index.

For a custom routing domain, wire `route_hooks` and `savings_hooks` separately. Use `savings_neighbors_fn = "path::neighbors"` for bounded construction. Only share feasibility by metric class when every owner in that class agrees.

## [When the scaffold is no longer enough](https://solverforge.org/reference/extend-domain/#suggested-module-layout)

- Create app-specific modules for larger domain logic.
- Move example constraints and sample fixtures into the app once they stop being
  representative of the starter project.
- Keep the generated scaffold thin so it stays a starter, not the source of
  truth.

## [Practical path](https://solverforge.org/reference/extend-domain/#a-practical-growth-path)
