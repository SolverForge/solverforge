//! Ownership through live single-element and grouped cheapest trials.

use super::*;
use crate::list_groups::{JointBounds, ListElementGroups, ListGroupPlacement};
use crate::phase::construction::run_construction_phase;
use crate::scope::StepControlPolicy;

struct Payload(usize);

impl Clone for Payload {
    fn clone(&self) -> Self {
        panic!("construction must move the source payload")
    }
}

fn access() -> ListCheapestInsertionPhase<Plan, Payload> {
    ListCheapestInsertionPhase::<Plan, Payload>::new(
        element_count,
        |plan| assigned(plan).into_iter().map(Payload).collect(),
        entity_count,
        list_len,
        |plan, entity, position, value| list_insert(plan, entity, position, value.0),
        |plan, entity, position| Payload(list_remove(plan, entity, position)),
        |plan, source| Payload(plan.elements[source]),
        |_, value| value.0,
        0,
    )
}

#[test]
fn cheapest_restores_interrupted_trials_and_reuses_the_source_for_commit() {
    for grouped in [false, true] {
        let plan = Plan {
            elements: vec![7, 4],
            routes: vec![vec![], vec![]],
            pinned_element: None,
            score: None,
        };
        let access = access();
        let (mut source, unassigned) = bind_runtime_list_source(&access, &plan)
            .unwrap()
            .into_parts();
        let groups = ListElementGroups::from_hook(
            2,
            |i| Some(plan.elements[i]),
            |key| *key,
            |_, out| out.extend([4, 7]),
        );
        let policy = StepControlPolicy::ObserveConfigLimits;
        let mut scope = SolverScope::new(director(plan, assigned_count_score));
        scope.start_solving();
        for limit in [Some(1), None] {
            scope.inphase_move_count_limit = limit;
            if grouped {
                run_cheapest_grouped(
                    &access,
                    &mut source,
                    &unassigned,
                    &groups,
                    &ListGroupPlacement::default(),
                    JointBounds::default(),
                    policy,
                    &mut scope,
                );
            } else {
                run_construction_phase(&mut scope, 0, "Cheapest-Insertion Construction", |phase| {
                    let mut observer = PhaseCheapestInsertionObserver::new(phase, policy);
                    run_cheapest(&access, &mut source, &unassigned, &mut observer);
                });
            }
            let plan = scope.working_solution();
            if limit.is_some() {
                assert_eq!(scope.stats().moves_evaluated(), 1);
                assert!(plan.routes.iter().all(Vec::is_empty));
                assert_eq!([source.element(0).0, source.element(1).0], [7, 4]);
            } else {
                assert_eq!(plan.routes, [vec![4, 7], vec![]]);
            }
        }
    }
}
