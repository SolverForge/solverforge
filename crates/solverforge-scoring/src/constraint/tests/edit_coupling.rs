// Edit coupling: how each constraint shape couples list edits of one class.

use solverforge_core::score::SoftScore;

use crate::api::constraint_set::{ConstraintSet, EditCoupling, IncrementalConstraint, ListField};
use crate::stream::collection_extract::{source, ChangeSource};
use crate::stream::collector::count;
use crate::stream::joiner::equal_bi;
use crate::stream::ConstraintFactory;

#[derive(Clone, Debug)]
struct Stop {
    id: usize,
}

#[derive(Clone, Debug)]
struct Van {
    visits: Vec<usize>,
    depots: Vec<usize>,
}

struct Plan {
    stops: Vec<Stop>,
    vans: Vec<Van>,
}

fn stops(plan: &Plan) -> &[Stop] {
    &plan.stops
}

fn vans(plan: &Plan) -> &[Van] {
    &plan.vans
}

fn van_visits(plan: &Plan, van: usize) -> &[usize] {
    &plan.vans[van].visits
}

const VANS: usize = 0;

fn factory() -> ConstraintFactory<Plan, SoftScore> {
    ConstraintFactory::new()
}

fn plan(visits: [Vec<usize>; 2]) -> Plan {
    Plan {
        stops: (0..4).map(|id| Stop { id }).collect(),
        vans: visits
            .into_iter()
            .map(|visits| Van {
                visits,
                depots: vec![7],
            })
            .collect(),
    }
}

fn coupling<C: IncrementalConstraint<Plan, SoftScore>>(
    constraint: &C,
    plan: &Plan,
) -> EditCoupling {
    constraint.edit_coupling(plan, VANS, van_visits as ListField<Plan>)
}

#[test]
fn uni_rows_couple_by_their_source() {
    let routed = plan([vec![0, 1], vec![2]]);
    let per_van = factory()
        .for_each(source(
            vans as fn(&Plan) -> &[Van],
            ChangeSource::Descriptor(VANS),
        ))
        .filter(|van: &Van| !van.visits.is_empty())
        .penalize(|van: &Van| SoftScore::of(van.visits.len() as i64))
        .named("per van");
    let per_stop = factory()
        .for_each(source(stops as fn(&Plan) -> &[Stop], ChangeSource::Static))
        .penalize(SoftScore::of(1))
        .named("per stop");
    assert_eq!(coupling(&per_van, &routed), EditCoupling::Independent);
    assert_eq!(coupling(&per_stop, &routed), EditCoupling::Unaffected);
    assert_eq!(
        (per_van, per_stop).edit_coupling_all(&routed, VANS, van_visits),
        EditCoupling::Independent
    );
}

#[test]
fn existence_over_the_held_values_couples_through_them() {
    let unplaced = factory()
        .for_each(source(stops as fn(&Plan) -> &[Stop], ChangeSource::Static))
        .if_not_exists((
            factory()
                .for_each(source(
                    vans as fn(&Plan) -> &[Van],
                    ChangeSource::Descriptor(VANS),
                ))
                .flattened(|van: &Van| &van.visits),
            equal_bi(|stop: &Stop| stop.id, |visit: &usize| *visit),
        ))
        .penalize(SoftScore::of(1))
        .named("unplaced");
    assert_eq!(
        coupling(&unplaced, &plan([vec![0, 1], vec![]])),
        EditCoupling::HeldValues
    );
    // No list holds a value, so nothing proves the children are the lists.
    assert_eq!(
        coupling(&unplaced, &plan([vec![], vec![]])),
        EditCoupling::Coupled
    );
}

#[test]
fn existence_over_other_children_or_filtered_owners_is_coupled() {
    let routed = plan([vec![0, 1], vec![2]]);
    let other_field = factory()
        .for_each(source(stops as fn(&Plan) -> &[Stop], ChangeSource::Static))
        .if_exists((
            factory()
                .for_each(source(
                    vans as fn(&Plan) -> &[Van],
                    ChangeSource::Descriptor(VANS),
                ))
                .flattened(|van: &Van| &van.depots),
            equal_bi(|stop: &Stop| stop.id, |depot: &usize| *depot),
        ))
        .penalize(SoftScore::of(1))
        .named("depot stop");
    let filtered = factory()
        .for_each(source(stops as fn(&Plan) -> &[Stop], ChangeSource::Static))
        .if_not_exists((
            factory()
                .for_each(source(
                    vans as fn(&Plan) -> &[Van],
                    ChangeSource::Descriptor(VANS),
                ))
                .filter(|van: &Van| van.visits.len() > 1)
                .flattened(|van: &Van| &van.visits),
            equal_bi(|stop: &Stop| stop.id, |visit: &usize| *visit),
        ))
        .penalize(SoftScore::of(1))
        .named("unplaced on long vans");
    assert_eq!(coupling(&other_field, &routed), EditCoupling::Coupled);
    assert_eq!(coupling(&filtered, &routed), EditCoupling::Coupled);
}

#[test]
fn grouped_rows_are_coupled() {
    let workload = factory()
        .for_each(source(
            vans as fn(&Plan) -> &[Van],
            ChangeSource::Descriptor(VANS),
        ))
        .group_by(|van: &Van| van.visits.len(), count())
        .penalize(|_: &usize, vans: &usize| SoftScore::of((*vans * *vans) as i64))
        .named("load spread");
    assert_eq!(
        coupling(&workload, &plan([vec![0], vec![1]])),
        EditCoupling::Coupled
    );
}
