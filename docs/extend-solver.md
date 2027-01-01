# Extend the Solver

[Open the full chapter on solverforge.org](https://solverforge.org/reference/extend-solver/)

The application supplies the plan type and the region partitioner in this example.

## [When to change solver behavior](https://solverforge.org/reference/extend-solver/#tune-in-this-order)

## [What to keep in mind](https://solverforge.org/reference/extend-solver/#what-belongs-where)

## [Committed writers and model callbacks](https://solverforge.org/reference/extend-solver/#committed-mutation-and-extension-contracts)

Sequential composite moves check doability on the caller's live director with
`is_doable_with_working_preview`: the left leg is applied on a snapshotted score
state, the right leg is checked against that previewed state, and the left leg
is undone and the score state restored before the check returns. It never
clones the solution for a mutable preview. Compiled Cartesian discovery uses the
same live-director transaction for right-child opening and every right pull.
Resource-aware cursor implementations receive `&mut D` rather than a solution
snapshot; they must restore all trial writes and score state before returning a
candidate. Ordinary `MoveCursor` extensions continue to receive `&S`; the public
non-compiled Cartesian selector still uses its owned preview director.

Cartesian neighborhoods compose selectors sequentially. The left child is
previewed first, the right child is opened against that preview state, and the
runtime only materializes the selected winning composite move by ownership after
forager choice. Left children that require full score evaluation during preview
are rejected up front.

Host bindings implementing `RuntimeHostCompoundProvider` through `solverforge-bridge`
receive `RuntimeProviderLimits<'_>` in `pull`. Repair constraint names now arrive
as a borrowed slice rather than an owned array. Convert them directly to host
values during the call. If a helper returns a host object, tie its lifetime to
the host context, independently of the request. Solver TOML is unchanged.

Model callbacks may read the whole solution: the `candidate_values`,
`nearby_value_candidates` / `nearby_entity_candidates`,
`nearby_value_distance_meter` / `nearby_entity_distance_meter`,
`construction_entity_order_key` / `construction_value_order_key` /
`construction_element_order_key` and `search_entity_order_key` /
`search_value_order_key` hooks, the list `element_owner_fn` restriction, and a
host binding's `DynamicScalarAccess::scalar_value_is_legal`. That dependency is unrestricted by default: never rely on a
callback's signature to infer row-locality, because a committed change anywhere
can change any callback's output. Construction enumeration and placement
therefore re-read committed global state per pull instead of trusting a cached
snapshot. A narrow-impact declaration is not inferred from signatures; until a
callback explicitly declares a narrow impact, assume it depends on all of `S`.

## [Construction routing](https://solverforge.org/docs/solverforge/solver/construction/)

When wiring a `ListVariableSlot` directly, borrow the element in construction
order, precedence duration, successor and group callbacks. The solver retains
the original payload until placement. Append related values to the supplied
output vector in declaration order. With `planning_model!`, the generated
adapter borrows the index and passes it to your hook as `usize` by value.

For Clarke-Wright, attach `with_savings_node_fn(|node| *node)` to a manual
index slot. For other payloads, return the node used by the distance and route
replacement callbacks. Source keys identify declarations and may differ from
route nodes.

## [Canonical selector defaults](https://solverforge.org/reference/extend-solver/#canonical-selector-defaults)

An explicit `value_candidate_limit` or `selected_count_limit` must be positive. Check the key path in the configuration error.

The `Acceptor` hooks `enable_adaptive_history()` and `search_window(progress)`
default to no-ops. The compiled runner enables adaptive history only for an
omitted acceptor under adaptive search. If you implement both hooks, keep
window updates inactive until enabled. A window ends after search work, not
elapsed time. Progress includes a new incumbent or a return to feasibility;
repair windows also count as progress so they do not trigger diversification.

## [Exact typed phases](https://solverforge.org/docs/solverforge/solver/phases/#typed-exact-search)

Exact tree search is available as a typed extension point, not as a runtime
fallback built from generated scalar slots. If a model needs exact search, add a
custom phase that owns its concrete decider and register it through the typed
search function. A custom phase implements `CustomSearchPhase<S>` against
`solverforge::{SolverScope, ProgressCallback}`; it draws randomness with
`SolverScope::random_below` and `random_u64`, which use the solve's seeded
generator. It reads the time it has left with `SolverScope::remaining_time`,
which counts the solve's time limit and any deadline it inherits as a
partition's child phase; a phase that takes a share of that time returns once
the share is spent instead of changing the solve's limit. Assignment-backed
scalar variables still belong to their
`ScalarGroup`; exact scalar assignment should not be configured as a second
path beside grouped assignment.

## [Partitioned search](https://solverforge.org/docs/solverforge/solver/phases/#partitioned-search)

Partitioned search is a poor fit when hard constraints couple entities across
partition boundaries, when merge cost dominates child solving, or when child
solutions need global coordination to stay feasible. Typed search registration
must name the partitioner explicitly; unregistered config fails at build time.

The search function registers only the partitioner; SolverForge runs the phase:

```rust,ignore
fn search<DM, IDM>(ctx: SearchContext<Plan, usize, DM, IDM>) -> impl Search<Plan, usize, DM, IDM>
where
    DM: CrossEntityDistanceMeter<Plan> + Clone + Debug + Send + 'static,
    IDM: CrossEntityDistanceMeter<Plan> + Clone + Debug + Send + 'static,
{
    ctx.defaults().partitioner("by_region", |_| ByRegion)
}
```

```toml
[[phases]]
type = "partitioned_search"
partitioner = "by_region"
thread_count = { count = 4 }

[[phases.child_phases]]
type = "construction_heuristic"
construction_heuristic_type = "first_fit"

[[phases.child_phases]]
type = "local_search"
```

With a solver-wide score calculation limit, partitions run in declaration
order. Each gets the remaining allowance, including scores spent inside
repairs. Move evaluators within a partition can still run in parallel.
Without that limit, `thread_count` controls concurrent partitions.

## [Real-time problem changes](https://solverforge.org/docs/solverforge/solver/solver-manager/#problem-changes)

`SolverManager::add_problem_change` queues a `ProblemChange<S>` (or a one-shot
`ClosureProblemChange`) on a running or paused job. Built-in phases stop at
their next control poll; custom phases must poll `solver_scope.should_terminate()`
in their step loop the same way they already must for pause and cancel.
The runtime then applies the batch to the best solution, rescores from scratch,
and restarts the phase sequence, calling `CustomSearchPhase::on_problem_change`
first so a custom phase can drop state sized or keyed by the previous solution.
A change mutates `score_director.working_solution_mut()` directly and must keep
fact indexes and planning-variable references valid. Run real-time jobs without
a solver-level time limit and end them with `cancel()`: configured limits stay
binding during re-construction.

## [Custom move tabu signatures](https://solverforge.org/docs/solverforge/solver/local-search/#tabu-identity)

A custom `Move` reports its tabu identity from `tabu_signature` as a
`MoveTabuSignature`. Build it from slices: `MoveTabuSignature::new(scope,
&move_id, &undo_move_id)` for a move with a distinct reverse identity, or
`MoveTabuSignature::new_self_undoing(scope, &move_id)` when the move undoes to
itself, then attach scoped tokens with `with_entity_tokens` and
`with_destination_value_tokens`. The constructors copy the ids into inline
storage, and the accessors (`move_id()`, `undo_id()`, `entity_tokens()`,
`destination_value_tokens()`) return slices, so a custom move needs no extra
dependency to describe itself.

## [Practical path](https://solverforge.org/reference/extend-solver/#practical-checklist)
