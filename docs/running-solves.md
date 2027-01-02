# Running solves

[Open the full chapter on solverforge.org](https://solverforge.org/docs/solverforge/solver/solver-manager/)

The [manager fixture](../crates/solverforge/tests/readme_examples/manager.rs) checks the snippets below. Submit the extra shift from a separate caller while the job is active, before cancellation.

## [Jobs](https://solverforge.org/docs/solverforge/solver/solver-manager/#solving)

Declare the manager as a `static` so it satisfies the `'static` lifetime
requirement:

```rust
use solverforge::{SolverEvent, SolverManager};

static MANAGER: SolverManager<MySchedule> = SolverManager::new();

let (job_id, mut events) = MANAGER.solve(problem).unwrap();

// A fast job may finish before the pause request. Only resume a settled pause.
if let Err(error) = MANAGER.pause(job_id) {
    eprintln!("Pause rejected: {error:?}");
}
while let Some(event) = events.blocking_recv() {
    match event {
        SolverEvent::Paused { .. } => {
            if let Err(error) = MANAGER.resume(job_id) {
                eprintln!("Resume rejected: {error:?}");
                break;
            }
            // Cancel here only to demonstrate early termination.
            if let Err(error) = MANAGER.cancel(job_id) {
                eprintln!("Cancel rejected: {error:?}");
            }
        }
        SolverEvent::Completed { .. } | SolverEvent::Cancelled { .. } => {
            if let Ok(snapshot) = MANAGER.get_snapshot(job_id, None) {
                let analysis = MANAGER.analyze_snapshot(job_id, Some(snapshot.snapshot_revision));
                if let Err(error) = analysis {
                    eprintln!("Analysis unavailable: {error:?}");
                }
            }
            MANAGER.delete(job_id).unwrap();
            break;
        }
        SolverEvent::Failed { error, .. } => {
            eprintln!("Solve failed: {error:?}");
            break;
        }
        _ => {}
    }
}
```

### [Pause, resume, cancel](https://solverforge.org/docs/solverforge/solver/solver-manager/#pause-resume-and-cancel)

### [Events](https://solverforge.org/reference/lifecycle-pause-resume-contract/)

### [Snapshots and analysis](https://solverforge.org/docs/solverforge/solver/solver-manager/#snapshots-and-analysis)

## [Real-time problem changes](https://solverforge.org/docs/solverforge/solver/solver-manager/#problem-changes)

```rust
use solverforge::ClosureProblemChange;

let id = MANAGER
    .add_problem_change(
        job_id,
        ClosureProblemChange::<MySchedule, _>::new("add shift", move |director| {
            director.working_solution_mut().shifts.push(new_shift);
        }),
    )
    .unwrap();
// Applied once telemetry.problem_changes_applied >= id.get(); the next
// BestSolution carries the changed problem and may score lower than before.
```

- Implement `ProblemChange<S>` for reusable changes.
- Changes are rejected once a job is cancelled, terminal, or past its final
  phase pass. Queued changes are discarded if cancellation or a configured
  limit stops the solve first.
- Run real-time jobs without a solver-level time limit and end them with
  `cancel()`, because configured limits stay binding during re-construction.

## [Telemetry](https://solverforge.org/docs/solverforge/solver/telemetry-and-traces/)

### Choosing and checking a search policy

Start with the model, constraints and a limit. The compiler chooses construction
and search from the model. Omission currently keeps the static schedule.

```toml
[termination]
step_count_limit = 20
```

To let eligible choices learn from committed moves, add `search_policy = "adaptive"`
**above** the first table. Keep the limit: with no declared phases and no limit,
the default local search does not run, so the solver rejects the adaptive request.
To replay a static solve, use this complete file:

```toml
search_policy = "static"
random_seed = 7
move_thread_count = "none"
[termination]
step_count_limit = 20
```

Keep the same solver build, input order, model, configuration, seed and fixed
work limit for replay. Automatic evaluator selection measures costs and can
change speculative work. A wall-clock deadline can change the number of moves
and the result. Static scheduling freezes selection policy, not the input or clock.

With `search_policy = "adaptive"` and no declared phases, ordinary scalar
change and swap selectors use the same seeded ordering and read strategy for
native and dynamic models with matching slot identities, row order and domains.
Static solves and explicitly declared phases retain their backend-specific
ordering, even when a phase leaves the selector unspecified.

A local-search phase inherits the solver policy unless it sets its own
`search_policy`. A phase requesting adaptation needs an eligible stratified
random union (2–65,535 positive equal or fixed weights) or a random or shuffled
assignment-backed group. A sequential union alone cannot learn. Decisions inside
a Cartesian product stay static, and so does every variable neighborhood descent
phase. A zero-weight branch cannot qualify the phase through its children. An
incompatible explicit adaptive phase fails during compilation; a solver-wide
request can skip incompatible phases if another qualifies. This check covers the
entire solve, including partition children.
For example, a partition can use a static local search while the final search
after merging the partitions learns from its own moves. If every phase opts
out, the solver rejects the unused adaptive request.

A solver-wide adaptive policy also prioritizes required grouped assignments
with fewer supported choices during construction. To change only local search,
set the policy on that phase instead.

When adaptive search selects a late-acceptance default, it can vary the history
length between half and twice the starting length. Few accepted candidates
lengthen the window; frequent accepted ties shorten it. Progress moves it back
toward its starting length. Plain late acceptance records committed steps.
Diversified late acceptance advances on each candidate considered by the
acceptor. Speculative results that never reach the acceptor count toward neither.
A committed new best that changes a hard or medium level resets the adaptive
history to that score. Soft-only improvements leave earlier scores in place.
An explicitly configured acceptor keeps its configured history length.

With the default simulated annealing acceptor, adaptive search can reheat
objective levels when progress stalls. A hard level that is still violated
reheats too. Once a step satisfies it, that level only cools for the rest of the
phase, but the search can still accept a hard regression while it is warm.
See [configuration](configuration.md) for Rust literal migration.

Use `SolverManager::solve` and read `metadata.telemetry.resolved_phase_plan`
on `SolverEvent::Completed`. The generated `solve_with_config` instead returns
the best solution directly, without publishing a completion event. Traverse
the plan's children and inspect `search_policy` and `search_policy_reason` on local
search nodes. Reasons distinguish phase and solver requests (`phase_request`,
`solver_request`), an inherited adaptive request the phase cannot use
(`incompatible_selector`) and no request at either level (`not_qualified`).
Inspect the acceptor, forager and order attributes there as well.
For example, `selector_eligibility` can read
`root=enabled_count;root[0]=zero_weight;root[1].selector=eligible`. Only the
second child is enabled, so the outer union cannot learn. The union inside
that child's limit can. Child indexes start at zero. Disabled branches and
Cartesian products stop the inspection. Eligibility describes the selector
structure; `search_policy` tells you whether learning is enabled.

On construction steps, `construction_ordering` tells you whether required
assignment rows were ranked by current support (`live_support`) or kept their
static order (`static`). Check `construction_ordering_reason`: only a solver-wide
adaptive request enables live ranking. A local phase request (`phase_only`)
leaves construction unchanged. Under adaptive search, explicit construction,
optional assignments and unsupported steps keep their static order. Skipped
default steps report `not_run` with `skipped_no_work` or `skipped_terminated`.

The plan lists a partitioned search's configured child phases once, with their
policies, not once per partition. Its node stays `opaque` because the
partitioner decides the split and merge. Child choices are absent from the
candidate trace. To make an unusable adaptive request in a
partition fail during compilation, set `search_policy = "adaptive"` on the child
local-search phase itself. The error path then names that phase.

For per-edge totals, set `max_entries` under `[candidate_trace]` and call
`get_telemetry_detail(job_id)` before deleting the job. On the candidate trace,
inspect `search_choices()` and look for a `redirect` on the selected lane. It
gives the previous and updated shares, the update boundary, the first consumed
turn that changed, and the lane the old weights would have chosen. The comparison uses the
same starting state and stops at the first difference. It survives pull-prefix
truncation. Absence of a redirect does not prove learning was disabled; a weight
change need not change any turn before the next update.
For a provider, `work.opens` counts cursor activations, even when the provider
returns nothing. `work.probes` includes every row submitted for normalization,
including invalid and duplicate rows. Later pulls from the same prepared cursor
do not pay that setup cost again.
For sorted and probabilistic selectors, the enclosing union pays for ranking
on the first pull. `work.probes` counts metric calls, including zero-weight
candidates, and `work.comparisons` counts comparisons during sorting.

The [first-use list test](../crates/solverforge/tests/resolved_policy_telemetry.rs)
reads these settings from the completed job without turning on candidate tracing:

| Configuration | `search_policy` | `search_policy_reason` |
| --- | --- | --- |
| Step limit alone | `static` | `not_qualified` |
| Add only `search_policy = "adaptive"` | `adaptive` | `solver_request` |
| Explicit static replay above | `static` | `solver_request` |

The test then fixes the seed and evaluator count in both static runs and
compares every traced pull. The [scalar and grouped tests](../crates/solverforge/tests/resolved_policy_telemetry/examples.rs)
use `solve_with_config` to run the graph and shift models with adaptive TOML
instead of their bundled static configurations, then rescore both solutions.

Run the public examples from the workspace root:

| Model | Command |
| --- | --- |
| Scalar graph coloring | `cargo run -p scalar-graph-coloring` |
| Grouped shift assignments | `cargo run -p minimal-shift-scheduling` |
| Ordered tour | `cargo run -p list-tsp` |

The [tour example](../examples/list-tsp/src/main.rs) prints `search_policy = adaptive`
and `search_policy_reason = solver_request` from the completed job. Its
[configuration](../examples/list-tsp/solver.toml) sets late acceptance explicitly
(`acceptor` starts with `configured:LateAcceptance`) and leaves the forager at
its default (`forager` starts with `default:`). The two selectors start with equal weights
and use stratified random order. Change `search_policy` to `"static"` and
rerun to compare the resolved settings. Both modes minimize the round trip from
the depot through four stops and back. The shortest distance is 24.

### Migrating custom search code from 0.32.2

In `solverforge-solver`, `Search` and `try_run_solver_with_config_and_search`
no longer require the list element type `V` to implement `Copy`, `Eq`, `Hash`
or `Into<usize>`. Keep those bounds on your own helpers only where needed.
Existing implementations of `Score`, `Acceptor` and the scoring traits need
no new methods. The added hooks all have defaults.

If you call hooks on a `ListVariableSlot` directly, pass `&element` to the
construction order and precedence duration callbacks and to the functions
returned by `precedence_successors_fn()` and `element_group_fn()`. The output
vector still takes owned values. See [construction routing](extend-solver.md#construction-routing)
for callback definitions and the Clarke-Wright node mapping.


## [Console output](https://solverforge.org/docs/solverforge/solver/console-and-logs/)

```
 ____        _                 _____
/ ___|  ___ | |_   _____ _ __ |  ___|__  _ __ __ _  ___
\___ \ / _ \| \ \ / / _ \ '__|| |_ / _ \| '__/ _` |/ _ \
 ___) | (_) | |\ V /  __/ |   |  _| (_) | | | (_| |  __/
|____/ \___/|_| \_/ \___|_|   |_|  \___/|_|  \__, |\___|
                                             |___/
                   v0.32.2 - Zero-Erasure Constraint Solver

  0.000s ▶ Solving │ 14 entities │ 5 candidates │ scale 9.799 x 10^0
  0.001s ▶ Construction Heuristic started
  0.001s ⚡ Construction Heuristic │          0 steps │       14,000/s │ 1 moves │ 0 accepted │ 1 calcs │ 0.0% │ -14hard/0soft │ 1 generated
  0.002s ◀ Construction Heuristic ended │ 1ms │ 14 steps │ 14,000 moves/s │ 14 moves │ 14 generated │ 14 accepted moves │ 14 calcs │ 0hard/-50soft
  0.002s ▶ Local Search started │ 0hard/-50soft
  1.002s ⚡    12,456 steps │      445,000/s │ 12,456 moves │ 1,234 accepted │ 12,456 calcs │ 9.9% │ -2hard/8soft │ 12,456 generated
  2.003s ⚡    24,891 steps │      448,000/s │ 24,891 moves │ 2,734 accepted │ 24,891 calcs │ 11.0% │ 0hard/12soft │ 24,891 generated
 30.001s ◀ Local Search ended │ 30s │ 104,864 steps │ 456,000 moves/s │ 11.9% accepted │ 104,864 moves │ 104,864 generated │ 12,456 accepted moves │ 104,864 calcs │ gen 1s 240ms │ eval 28s 760ms │ 0hard/15soft
 30.001s ■ Solving complete │ 0hard/15soft │ FEASIBLE

╔══════════════════════════════════════════════════════════╗
║                 FEASIBLE SOLUTION FOUND                  ║
╠══════════════════════════════════════════════════════════╣
║  Final Score:                            0hard/15soft    ║
║  Moves Generated:                            104,864     ║
║  Steps:                                      104,864     ║
║  Generation Time:                              1.24s     ║
║  Evaluation Time:                             28.76s     ║
║  Moves/s:                                    456,000     ║
║  Moves Evaluated:                            104,864     ║
║  Moves Accepted:                              12,456     ║
║  Score Calcs:                                104,864     ║
║  Acceptance:                                  11.9%      ║
╚══════════════════════════════════════════════════════════╝
```

### [Log levels](https://solverforge.org/docs/solverforge/solver/console-and-logs/#log-levels)