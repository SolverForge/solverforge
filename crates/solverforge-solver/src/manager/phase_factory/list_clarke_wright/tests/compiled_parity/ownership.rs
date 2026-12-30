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

#[test]
fn sparse_route_nodes_are_projected_once_per_unassigned_declaration() {
    let plan = Plan {
        score: None,
        elements: vec![13, 71, 0, 89, 107, 401],
        routes: vec![vec![71], vec![], vec![]],
    };
    let slot = ListFixture::from_static(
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
    );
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
