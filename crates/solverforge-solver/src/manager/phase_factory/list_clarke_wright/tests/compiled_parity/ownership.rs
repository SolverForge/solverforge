//! Frozen source offsets, stable keys and sparse route nodes are independent.

use super::*;
use std::cell::Cell;

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
    static CONVERSIONS: Cell<usize> = const { Cell::new(0) };
    static CLONES: Cell<usize> = const { Cell::new(0) };
}

#[derive(Debug, PartialEq)]
struct Customer(usize);

impl Clone for Customer {
    fn clone(&self) -> Self {
        CLONES.set(CLONES.get() + 1);
        Self(self.0)
    }
}

fn route_node(customer: &Customer) -> usize {
    CONVERSIONS.set(CONVERSIONS.get() + 1);
    assert_ne!(customer.0, 71, "assigned payload was converted");
    customer.0
}

type CustomerSlot =
    ListFixture<Plan, Customer, DefaultCrossEntityDistanceMeter, DefaultCrossEntityDistanceMeter>;

fn customer_slot(feasible: fn(&Plan, usize, &[usize]) -> bool) -> CustomerSlot {
    ListFixture::from_static(
        ListVariableSlot::new(
            "Vehicle",
            element_count,
            |plan| assigned_elements(plan).into_iter().map(Customer).collect(),
            list_len,
            |_, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |_, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            list_reverse,
            |_, _, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |_, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            |plan, idx| {
                READS.set(READS.get() + 1);

                Customer(plan.elements[idx])
            },
            |_, node: &Customer| node.0 + 1000,
            entity_count,
            DefaultCrossEntityDistanceMeter,
            DefaultCrossEntityDistanceMeter,
            "visits",
            0,
            None,
            Some(replace_route),
            None,
            None,
            None,
            Some(depot),
            Some(metric_class),
            Some(distance),
            Some(feasible),
        )
        .with_savings_node_fn(route_node),
        0,
    )
}

#[test]
fn sparse_route_nodes_are_projected_once_per_unassigned_declaration() {
    let plan = Plan {
        score: None,
        elements: vec![13, 71, 0, 89, 107, 401],
        routes: vec![vec![71], vec![], vec![]],
    };
    READS.set(0);
    CONVERSIONS.set(0);
    CLONES.set(0);
    let slot = customer_slot(feasible);
    let slot = slot.access();
    let (source, unassigned) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
    assert_eq!(unassigned, [0, 2, 3, 4, 5]);
    let mut scope = SolverScope::new(round_robin_director(plan));
    execute_runtime_list_clarke_wright(
        &slot,
        &source,
        &unassigned,
        None,
        crate::scope::StepControlPolicy::ObserveConfigLimits,
        &mut scope,
    )
    .unwrap();
    let routes = &scope.working_solution().routes;
    assert_eq!(routes[0], [71]);
    let mut nodes = routes[1..].iter().flatten().copied().collect::<Vec<_>>();
    nodes.sort_unstable();
    assert_eq!(nodes, [13, 89, 107, 401]);
    assert_eq!(READS.get(), 6);
    assert_eq!(CONVERSIONS.get(), unassigned.len());
    assert_eq!(CLONES.get(), 0);
}

#[test]
fn cancellation_on_last_balanced_insertion_discards_the_seed() {
    use std::sync::atomic::{AtomicBool, Ordering};

    static CANCEL: AtomicBool = AtomicBool::new(false);
    let slot = customer_slot(|_, _, route| {
        if route.len() == 2 {
            CANCEL.store(true, Ordering::SeqCst);
        }
        true
    });
    let slot = slot.access();
    let plan = Plan {
        score: None,
        elements: vec![13, 71, 89],
        routes: vec![vec![71], vec![]],
    };
    let (source, unassigned) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
    let mut scope = SolverScope::new(round_robin_director(plan)).with_terminate(Some(&CANCEL));
    execute_runtime_list_clarke_wright(
        &slot,
        &source,
        &unassigned,
        None,
        crate::scope::StepControlPolicy::ObserveConfigLimits,
        &mut scope,
    )
    .unwrap();
    assert_eq!(scope.stats().moves_accepted(), 2);
    assert_eq!(scope.stats().moves_applied(), 0);
    assert_eq!(scope.working_solution().routes, [vec![71], vec![]]);
    assert_eq!(
        scope.terminal_reason(),
        crate::manager::SolverTerminalReason::Cancelled
    );
}

#[test]
fn matched_source_offsets_transfer_their_buffer_to_the_working_route() {
    use super::super::super::{commit::commit_complete_routes, route_state::RouteSource};
    use crate::phase::construction::{run_construction_phase, PendingConstructionMoveTelemetry};

    let slot = customer_slot(feasible);
    let slot = slot.access();
    let plan = Plan {
        score: None,
        elements: vec![13, 71, 89],
        routes: vec![vec![71], vec![]],
    };
    let (source, unassigned) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
    let source = RouteSource::new(&slot, &source, &unassigned);
    let offsets = vec![2, 0];
    let original = offsets.as_ptr();
    let mut scope = SolverScope::new(round_robin_director(plan));
    run_construction_phase(&mut scope, 0, "Route transfer", |phase| {
        commit_complete_routes(
            phase,
            &slot,
            &[1],
            vec![(1, source.finish_route(offsets))],
            crate::scope::StepControlPolicy::ObserveConfigLimits,
            PendingConstructionMoveTelemetry::default(),
        );
    });
    let routes = &scope.working_solution().routes;
    assert_eq!(routes[0], [71]);
    assert_eq!(routes[1], [89, 13]);
    assert_eq!(routes[1].as_ptr(), original);
}
