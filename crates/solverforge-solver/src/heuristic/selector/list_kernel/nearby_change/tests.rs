use std::cell::Cell;

use solverforge_config::SelectionOrder;

use super::*;
use crate::heuristic::selector::list_kernel::NativeChangeEmitter;
use crate::heuristic::selector::precedence_route::PrecedenceRouteHooks;
use crate::test_utils::TestSolution;

#[derive(Debug)]
struct Distances<'a>(&'a Cell<usize>);

impl NearbyChangeProbe<TestSolution> for Distances<'_> {
    fn distance(&self, _: &TestSolution, _: usize, _: usize, _: usize, dest: usize) -> f64 {
        self.0.set(self.0.get() + 1);
        (6 - dest) as f64
    }

    fn has_owner_binding(&self) -> bool {
        false
    }

    fn owner_restriction(
        &self,
        _: &TestSolution,
        _: usize,
        _: usize,
        _: usize,
    ) -> Option<OwnerRestriction> {
        unreachable!()
    }
}

struct StopAfterFirstDistance<'a>(&'a Cell<usize>);

impl Observe for StopAfterFirstDistance<'_> {
    fn stopped(&mut self) -> bool {
        self.0.get() == 1
    }
}

#[test]
fn interrupted_cycle_check_resumes_partial_ranking_in_seeded_order() {
    let solution = TestSolution::new();
    let calls = Cell::new(0);
    let open = || {
        let graph = PrecedenceRouteHooks::new(|_, _, _| {}, |_| 1, |_, _| 6, |_, _, i| Some(i))
            .build_graph_with_elements(&solution, &[0, 1, 2, 3, 4, 5]);
        let emitter = NativeChangeEmitter::new(
            |_, _| 6,
            |_, _, i| Some(i),
            |_, _, _| unreachable!(),
            |_, _, _, _| unreachable!(),
            "route",
            0,
        );
        NearbyChangeCursor::new(
            emitter,
            Distances(&calls),
            vec![0],
            vec![6],
            1,
            MoveStreamContext::new(3, 42, None).with_selection_order(SelectionOrder::Shuffled),
            true,
            3,
            0,
            STATIC_NEARBY_CHANGE_SOURCE_SALT,
        )
        .with_precedence_route_graph(Some(graph))
    };
    let mut resumed = open();
    assert!(resumed
        .pull(&solution, &mut StopAfterFirstDistance(&calls))
        .is_none());
    assert!(resumed.pending_destination.is_some());
    assert_eq!(resumed.destinations.len(), 1);
    let drain = |mut cursor: NearbyChangeCursor<
        TestSolution,
        NativeChangeEmitter<TestSolution, usize>,
        Distances<'_>,
    >| {
        std::iter::from_fn(|| cursor.pull(&solution, &mut ()))
            .map(|m| (m.source_position(), m.dest_position()))
            .collect::<Vec<_>>()
    };
    let actual = drain(resumed);
    let resumed_calls = calls.replace(0);
    assert_eq!(actual, drain(open()));
    assert_eq!(resumed_calls, calls.get());
}
