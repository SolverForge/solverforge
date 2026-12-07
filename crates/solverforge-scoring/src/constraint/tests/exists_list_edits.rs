//! List edits re-key a flattened existence right side by the keys they move.

use solverforge_core::score::SoftScore;

use crate::api::constraint_set::IncrementalConstraint;
use crate::stream::collection_extract::{source, ChangeSource};
use crate::stream::joiner::equal_bi;
use crate::stream::ConstraintFactory;

#[derive(Clone, Debug)]
struct Plan {
    customers: Vec<usize>,
    routes: Vec<Vec<usize>>,
}

fn customers(plan: &Plan) -> &[usize] {
    plan.customers.as_slice()
}

fn routes(plan: &Plan) -> &[Vec<usize>] {
    plan.routes.as_slice()
}

/// A seeded linear congruential stream, so every run edits the same way.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % bound
    }
}

/// One list edit applied to `plan`: an insert, a removal, an in-list move or
/// a move between two routes whose retractions and inserts interleave.
fn edit(
    constraint: &mut impl IncrementalConstraint<Plan, SoftScore>,
    plan: &mut Plan,
    rng: &mut Lcg,
) -> SoftScore {
    let route_count = plan.routes.len();
    let a = rng.below(route_count);
    let b = rng.below(route_count);
    let mut delta = SoftScore::of(0);
    match rng.below(4) {
        0 => {
            delta = delta + constraint.on_retract(plan, a, 0);
            let position = rng.below(plan.routes[a].len() + 1);
            let value = rng.below(plan.customers.len() + 2);
            plan.routes[a].insert(position, value);
            delta = delta + constraint.on_insert(plan, a, 0);
        }
        1 if !plan.routes[a].is_empty() => {
            delta = delta + constraint.on_retract(plan, a, 0);
            let position = rng.below(plan.routes[a].len());
            plan.routes[a].remove(position);
            delta = delta + constraint.on_insert(plan, a, 0);
        }
        2 if plan.routes[a].len() > 1 => {
            delta = delta + constraint.on_retract(plan, a, 0);
            let from = rng.below(plan.routes[a].len());
            let value = plan.routes[a].remove(from);
            let to = rng.below(plan.routes[a].len() + 1);
            plan.routes[a].insert(to, value);
            delta = delta + constraint.on_insert(plan, a, 0);
        }
        3 if a != b && !plan.routes[a].is_empty() => {
            delta = delta + constraint.on_retract(plan, a, 0);
            delta = delta + constraint.on_retract(plan, b, 0);
            let from = rng.below(plan.routes[a].len());
            let value = plan.routes[a].remove(from);
            let to = rng.below(plan.routes[b].len() + 1);
            plan.routes[b].insert(to, value);
            delta = delta + constraint.on_insert(plan, a, 0);
            delta = delta + constraint.on_insert(plan, b, 0);
        }
        _ => {}
    }
    delta
}

fn run(constraint: &mut impl IncrementalConstraint<Plan, SoftScore>, seed: u64) {
    let mut plan = Plan {
        customers: (0..10).collect(),
        routes: vec![vec![0, 1, 2, 3], vec![4, 4, 5], Vec::new()],
    };
    let mut rng = Lcg(seed);
    let mut total = constraint.initialize(&plan);
    assert_eq!(total, constraint.evaluate(&plan));
    for step in 0..400 {
        total = total + edit(constraint, &mut plan, &mut rng);
        assert_eq!(
            total,
            constraint.evaluate(&plan),
            "seed {seed}, step {step}, routes {:?}",
            plan.routes
        );
    }
}

#[test]
fn flattened_not_exists_list_edits_match_evaluate() {
    for seed in 0..8 {
        let mut unassigned = ConstraintFactory::<Plan, SoftScore>::new()
            .for_each(source(
                customers as fn(&Plan) -> &[usize],
                ChangeSource::Static,
            ))
            .if_not_exists((
                ConstraintFactory::<Plan, SoftScore>::new()
                    .for_each(source(
                        routes as fn(&Plan) -> &[Vec<usize>],
                        ChangeSource::Descriptor(0),
                    ))
                    .flattened(|route: &Vec<usize>| route),
                equal_bi(|customer: &usize| *customer, |visit: &usize| *visit),
            ))
            .penalize(SoftScore::of(1))
            .named("unassigned");
        run(&mut unassigned, seed);
    }
}

#[test]
fn flattened_exists_list_edits_match_evaluate() {
    for seed in 0..8 {
        let mut assigned = ConstraintFactory::<Plan, SoftScore>::new()
            .for_each(source(
                customers as fn(&Plan) -> &[usize],
                ChangeSource::Static,
            ))
            .if_exists((
                ConstraintFactory::<Plan, SoftScore>::new()
                    .for_each(source(
                        routes as fn(&Plan) -> &[Vec<usize>],
                        ChangeSource::Descriptor(0),
                    ))
                    .flattened(|route: &Vec<usize>| route),
                equal_bi(|customer: &usize| *customer, |visit: &usize| *visit),
            ))
            .penalize(SoftScore::of(1))
            .named("assigned");
        run(&mut assigned, seed);
    }
}

#[test]
fn filtered_flattened_list_edits_match_evaluate() {
    for seed in 0..8 {
        let mut on_long_routes = ConstraintFactory::<Plan, SoftScore>::new()
            .for_each(source(
                customers as fn(&Plan) -> &[usize],
                ChangeSource::Static,
            ))
            .if_not_exists((
                ConstraintFactory::<Plan, SoftScore>::new()
                    .for_each(source(
                        routes as fn(&Plan) -> &[Vec<usize>],
                        ChangeSource::Descriptor(0),
                    ))
                    .filter(|route: &Vec<usize>| route.len() > 2)
                    .flattened(|route: &Vec<usize>| route),
                equal_bi(|customer: &usize| *customer, |visit: &usize| *visit),
            ))
            .penalize(SoftScore::of(1))
            .named("not on a long route");
        run(&mut on_long_routes, seed);
    }
}
