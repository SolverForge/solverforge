# Modeling

[Open the full chapter on solverforge.org](https://solverforge.org/docs/solverforge/modeling/)

Start with the complete shift model, then use the smaller Rust fixtures to try list and shadow declarations.

## [The model manifest](https://solverforge.org/docs/solverforge/modeling/planning-solutions/)

`#[planning_solution]` generates a collection source function per collection,
such as `Schedule::shifts()`, which constraints consume through
`ConstraintFactory::for_each(...)`. It also generates a matching
extension trait, ScheduleConstraintStreams for a `Schedule` solution; with that
trait imported you can write the shorthand `ConstraintFactory::new().shifts()`.

The [`minimal-shift-scheduling`](../examples/minimal-shift-scheduling/) example
is the smallest complete model in the repository. Read its files in this order:

1. [`src/domain/mod.rs`](../examples/minimal-shift-scheduling/src/domain/mod.rs)
   declares the model with `solverforge::planning_model!`.
2. [`src/domain/nurse.rs`](../examples/minimal-shift-scheduling/src/domain/nurse.rs)
   defines the problem facts.
3. [`src/domain/shift.rs`](../examples/minimal-shift-scheduling/src/domain/shift.rs)
   defines the planning entities and the `nurse_idx` planning variable.
4. [`src/domain/schedule.rs`](../examples/minimal-shift-scheduling/src/domain/schedule.rs)
   owns the solution, the constraints, the `solver.toml` link and the
   assignment-backed `ScalarGroup` hooks.
5. [`solver.toml`](../examples/minimal-shift-scheduling/solver.toml) configures
   required-shift assignment construction and grouped scalar local search.
6. [`src/main.rs`](../examples/minimal-shift-scheduling/src/main.rs) builds a
   small schedule, starts `SolverManager`, consumes solver events and prints
   the completed assignment.

## [Scalar variables](https://solverforge.org/docs/solverforge/modeling/planning-entities/)

## [List variables](https://solverforge.org/docs/solverforge/modeling/list-variables/)

```rust
#[planning_entity]
pub struct Route {
    #[planning_id]
    pub id: usize,

    #[planning_list_variable(element_collection = "visits")]
    pub visit_order: Vec<usize>,
}

#[planning_solution]
pub struct Plan {
    #[problem_fact_collection]
    pub visits: Vec<Visit>,

    #[planning_entity_collection]
    pub routes: Vec<Route>,

    #[planning_score]
    pub score: Option<HardSoftScore>,
}
```

### [Cascading shadows across lists](https://solverforge.org/docs/solverforge/modeling/list-shadows/)

```rust
#[planning_solution]
#[shadow_variable_updates(
    list_owner = "machines",
    inverse_field = "machine",
    previous_field = "previous",
    next_field = "next",
    cascading_field = "start",
    cascading_compute = "compute_start",
    cascading_dependencies = "task_dependencies"
)]
pub struct Shop {
    #[planning_entity_collection]
    pub machines: Vec<Machine>,

    #[problem_fact_collection]
    pub tasks: Vec<Task>,

    #[planning_score]
    pub score: Option<HardSoftScore>,
}

impl Shop {
    fn end(&self, task: usize) -> Option<i64> {
        let task = &self.tasks[task];
        task.start.map(|start| start + task.duration)
    }

    // After the previous task on the machine and the task it waits on.
    pub fn compute_start(&self, task: usize) -> Option<i64> {
        let mut start = 0;
        if let Some(previous) = self.tasks[task].previous {
            start = start.max(self.end(previous)?);
        }
        if let Some(dependency) = self.tasks[task].waits_on {
            start = start.max(self.end(dependency)?);
        }
        Some(start)
    }

    pub fn task_dependencies(&self, task: usize) -> Option<usize> {
        self.tasks[task].waits_on
    }
}
```

#### [Joint groups](https://solverforge.org/docs/solverforge/modeling/list-variables/#joint-groups)

Some elements in different lists must be timed together: a job that needs
two technicians starts when the later of them arrives, so each technician's
visit waits on the other's arrival. Declaring that as two dependencies would
be a cycle. Declare the visits peers instead:

```rust
#[planning_solution]
#[shadow_variable_updates(
    list_owner = "technicians",
    inverse_field = "technician",
    previous_field = "previous",
    next_field = "next",
    cascading_field = "start",
    cascading_compute = "compute_start",
    cascading_peers = "visit_partners"
)]
pub struct Crew {
    #[planning_entity_collection]
    pub technicians: Vec<Technician>,

    #[problem_fact_collection]
    pub visits: Vec<Visit>,

    #[planning_score]
    pub score: Option<HardSoftScore>,
}

impl Crew {
    // When the technician can be at the visit.
    fn arrival(&self, visit: usize) -> Option<i64> {
        match self.visits[visit].previous {
            Some(previous) => {
                let left = self.visits[previous].start? + self.visits[previous].duration;
                Some(left + self.visits[visit].travel_from[previous])
            }
            None => Some(0),
        }
    }

    // When the last assigned technician of the job arrives.
    pub fn compute_start(&self, visit: usize) -> Option<i64> {
        let mut start = self.arrival(visit)?;
        for &partner in &self.visits[visit].partners {
            if self.visits[partner].technician.is_some() {
                start = start.max(self.arrival(partner)?);
            }
        }
        Some(start)
    }

    pub fn visit_partners(&self, visit: usize) -> Vec<usize> {
        self.visits[visit].partners.clone()
    }
}
```

### [Fixed element owners](https://solverforge.org/docs/solverforge/modeling/precedence/)

A list variable can pin elements to owners with
`#[planning_list_variable(element_collection = "...", element_owner_fn = "...")]`.
The hook has the signature `fn(&Solution, usize) -> Option<usize>`:

- `Some(owner)` is the only owner entity index allowed for that element;
- `None` leaves the element unrestricted;
- an out-of-range owner index is invalid. It is never widened to
  unrestricted.

When the model is assembled through `planning_model!`, the hook must be visible
from the manifest root module. Construction, Clarke-Wright construction,
ruin/recreate and owner-changing list neighborhoods honor the hook. Moves that
only reorder within one owner stay available. Fixed owners also override
the capacity preference below.

### First-fit capacity

For a hard limit on the number of items per owner, declare the owner field
with `#[planning_list_variable(element_collection = "stop_values", first_fit_capacity = "capacity")]`.
The field must be a nonnegative integer representable as `usize`. Keep the
capacity constraint in the score: the field guides construction, not local search.
First fit reads current lengths during assignment refresh, including after a
problem change. It inserts at the front of the first unpinned owner with room.
If all are full it uses the first unpinned owner. Fixed ownership takes priority.
Without a declared limit, generated lists start on the first unpinned owner.
If a placement worsens the hard score or leaves an infeasible hard score
unchanged, first fit can compare one other owner from the shortest lists.
When a shorter list wins, first fit uses the previous length as a hint for
subsequent placements in this pass. This does not infer a general constraint:
for weighted loads or owner-specific rules, `list_cheapest_insertion` compares
all allowed insertions.

### [Element groups](https://solverforge.org/docs/solverforge/modeling/element-groups/)

```rust
/// A vehicle that drives to its stops in list order.
#[planning_entity]
pub struct Vehicle {
    /// Stable vehicle id.
    #[planning_id]
    pub id: usize,

    /// The stops the vehicle makes, in order.
    #[planning_list_variable(element_collection = "stops", element_group_fn = "job_stops")]
    pub stops: Vec<usize>,
}

/// A job's pick-up and drop-off, in that order; a single stop has no group.
pub(super) fn job_stops(plan: &super::Deliveries, stop: usize, members: &mut Vec<usize>) {
    if let Some(job) = plan.stops[stop].job {
        members.extend([2 * job, 2 * job + 1]);
    }
}
```

### [Source identity in list construction](https://solverforge.org/docs/solverforge/modeling/list-variables/#stable-element-source-identity)

## [Pinning](https://solverforge.org/docs/solverforge/modeling/planning-entities/)

## [Vehicle routing (CVRP profile)](https://solverforge.org/docs/solverforge/modeling/vehicle-routes/)

## [Host-language bindings](https://solverforge.org/reference/crate-map/)

`solverforge-bridge` holds the contracts that host-language bindings (such as
the Python bindings) build on: logical entity, fact and variable IDs, dynamic
score support, descriptor-resolved scalar and list slots, lazy nearby-source
adapters, and explicit dynamic-list access and metadata. Bindings depend on it
directly; Rust applications do not need it.
