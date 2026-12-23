# Constraints and scores

[Open the full chapter on solverforge.org](https://solverforge.org/docs/solverforge/constraints/)

The Rust examples below compile in the [scoring fixtures](../crates/solverforge/tests/readme_examples/). Each example uses its own model.

## [Score types](https://solverforge.org/docs/solverforge/constraints/score-types/)

```rust
use solverforge::prelude::*;

// Single-level score
let score = SoftScore::of(-5);

// Two-level score (hard + soft)
let score = HardSoftScore::of(-2, 100);
assert!(!score.is_feasible());  // Hard score < 0

// Three-level score
let score = HardMediumSoftScore::of(0, -50, 200);

// Decimal precision
let score = HardSoftDecimalScore::of_scaled(0, -12_345_000);

// N-level configurable
let score = BendableScore::<2, 2>::of([0, -1], [-50, -100]);
```

## [What streams can do](https://solverforge.org/docs/solverforge/constraints/constraint-streams/)

## [Grouping and collectors](https://solverforge.org/docs/solverforge/constraints/collectors/)

A grouped scoring weight receives both the group key and the collected result:

```rust
ConstraintFactory::<Schedule, HardSoftScore>::new()
    .for_each(Schedule::shifts())
    .filter(|shift: &Shift| shift.nurse_idx.is_some())
    .group_by(
        |shift: &Shift| shift.nurse_idx.unwrap_or(usize::MAX),
        consecutive_runs(|shift: &Shift| shift.day),
    )
    .penalize(|_nurse_idx: &usize, runs: &Runs| {
        let excess_days = runs
            .runs()
            .iter()
            .map(|run| run.point_count().saturating_sub(2) as i64)
            .sum();
        HardSoftScore::of_soft(excess_days)
    })
    .named("Long work streaks");
```

## [Shared grouped terminals](https://solverforge.org/docs/solverforge/constraints/node-sharing/)

```rust
#[solverforge_constraints]
fn define_constraints() -> impl ConstraintSet<Schedule, HardSoftScore> {
    let g = ConstraintFactory::<Schedule, HardSoftScore>::new();
    let nurse_presence = g
        .for_each(Schedule::shifts())
        .filter(|shift: &Shift| shift.nurse_idx.is_some())
        .group_by(
            |shift: &Shift| shift.nurse_idx.unwrap_or(usize::MAX),
            indexed_presence(|shift: &Shift| shift.day),
        );

    (
        nurse_presence
            .penalize(consecutive_work_bounds)
            .named("consecutiveWorkBounds"),
        nurse_presence
            .penalize(consecutive_off_bounds)
            .named("consecutiveOffBounds"),
        nurse_presence
            .penalize(working_weekends)
            .named("workingWeekends"),
    )
}
```

The three terminals share the grouped work. Their identity, ordering, metadata
and score explanation stay independent.

## [Joins](https://solverforge.org/docs/solverforge/constraints/joiners/)

```rust
use solverforge::prelude::*;
use solverforge::stream::joiner::{equal_bi, equal_on};
use solverforge::stream::relational::{Leaf, operator::Pair};

fn night_shift_staffed() -> impl IncrementalConstraint<Schedule, SoftScore> {
    ConstraintFactory::<Schedule, SoftScore>::new()
        .for_each(Schedule::assignments())
        // Relationship 1 (u32): assignment.shift_id == shift.id
        .join((
            ConstraintFactory::<Schedule, SoftScore>::new().for_each(Schedule::shifts()),
            equal_bi(
                |a: &Assignment| a.shift_id,
                |s: &Shift| s.id,
            ),
        ))
        // Relationship 2 (String): the whole (assignment, shift) row
        // joined to an employee on the employee code.
        .join((
            ConstraintFactory::<Schedule, SoftScore>::new().for_each(Schedule::employees()),
            equal_on(
                |row: &Pair<Leaf<'_, Assignment>, Leaf<'_, Shift>>| {
                    row.left.entity.employee_code.clone()
                },
                |e: &Leaf<'_, Employee>| e.entity.code.clone(),
            ),
        ))
        .filter(|_a: &Assignment, s: &Shift, _e: &Employee| s.night)
        .penalize(SoftScore::of(1))
        .named("night shift staffed")
}
```

### [Conditions](https://solverforge.org/docs/solverforge/constraints/joiners/#available-joiners)

| Condition | How candidates are found |
|-----------|--------------------------|
| Equality (`equal_bi`, `equal_on`) | Indexed lookup |
| Comparison (`less_than`, `greater_than`, and their `_or_equal` forms) | Own index |
| Interval `overlapping` | Own index |
| Arbitrary predicate | Scan of the retained opposite rows |

Combine conditions with `.and(...)`. `equal_bi(..).and(less_than(..))` indexes
the equality part and checks the comparison as an exact residual. Fluent
right-hand targets implement `CollectionExtract`, which includes filtered unary
streams. At the low-level operator layer either `JoinNode` input may be a
compatible derived producer.

### [Filter before the first equality join](https://solverforge.org/docs/solverforge/constraints/joiners/#source-filters-and-target-boundaries)

### [Arity](https://solverforge.org/docs/solverforge/constraints/constraint-streams/)

## [Score analysis](https://solverforge.org/docs/solverforge/constraints/score-analysis/)

Each `ConstraintAnalysis` reports the weighted `score` and the constraint's
`weight_multiplier`, so a disabled constraint (`0`) is distinguishable from a
satisfied one. For analysis of a running job, see
[Running solves](running-solves.md).

```rust
use solverforge::analyze;

let analysis = analyze(&solution);

println!("Score: {}", analysis.score);
for constraint in &analysis.constraints {
    println!("  {}: {}", constraint.name, constraint.score);
}
```

## [Runtime constraint weights](https://solverforge.org/docs/solverforge/constraints/constraint-weights/)

Validate multipliers before submitting the solution. To replace them on an active job, send a problem change.

```rust
#[planning_solution(constraints = "define_constraints")]
pub struct Schedule {
    #[planning_entity_collection]
    pub shifts: Vec<Shift>,

    #[constraint_weights]
    pub weights: ConstraintWeights,

    #[planning_score]
    pub score: Option<HardSoftScore>,
}
```

```rust
let mut weights = ConstraintWeights::new();
weights.set("Travel time", 10).set("Overtime", 0);
Schedule::validate_constraint_weights(&weights)?;
```

For fine-grained sliders, author base weights at the finest granularity and
ship baseline multipliers in the data, for example `{"Travel time": 10}` with a
slider over `0..=20`.

```rust
MANAGER.add_problem_change(
    job_id,
    ClosureProblemChange::<Schedule, _>::new("reweight", move |director| {
        director.working_solution_mut().weights = weights.clone();
    }),
)?;
```
