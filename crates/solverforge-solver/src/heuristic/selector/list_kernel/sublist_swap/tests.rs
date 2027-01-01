use solverforge_config::SelectionOrder;

use super::{MoveStreamContext, Observe, SelectedListOwners, SublistSwapCursor};
use crate::heuristic::selector::list_kernel::NativeWindowEmitter;
use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
use crate::test_utils::TestSolution;

struct StopOnce {
    polls: usize,
    at: usize,
}

impl Observe for StopOnce {
    fn stopped(&mut self) -> bool {
        self.polls += 1;
        self.polls == self.at
    }
}

type Cursor = SublistSwapCursor<TestSolution, NativeWindowEmitter<TestSolution, usize>>;

fn open(seed: u64) -> Cursor {
    let emitter = NativeWindowEmitter::new(
        |_, _| 6,
        |_, _, i| Some(i),
        |_, _, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        "route",
        0,
    );
    let context =
        MoveStreamContext::new(0, seed, None).with_selection_order(SelectionOrder::Random);
    SublistSwapCursor::new(
        emitter,
        vec![0],
        vec![6],
        context,
        1,
        3,
        SelectedListOwners::FixedToCurrent,
        0,
    )
}

fn drain(mut cursor: Cursor) -> Vec<[usize; 4]> {
    std::iter::from_fn(|| cursor.pull(&mut ()))
        .map(|m| {
            [
                m.first_start(),
                m.first_end(),
                m.second_start(),
                m.second_end(),
            ]
        })
        .collect()
}

#[test]
fn interrupted_second_segment_retries_the_same_seeded_swap() {
    let expected = drain(open(7));
    assert_ne!(expected, drain(open(31)));
    let observed = || {
        let graph = build_precedence_route_graph(
            &(),
            &[0, 1, 2, 3, 4, 5],
            |_, _, _| {},
            |_| 1,
            |_, _| 6,
            |_, _, i| Some(i),
        );
        open(7).with_precedence_route_graph(Some(graph))
    };
    let mut work = StopOnce { polls: 0, at: 0 };
    assert!(open(7).pull(&mut work).is_some());
    let enumeration = work.polls;
    work.polls = 0;
    assert!(observed().pull(&mut work).is_some());
    assert!(work.polls > enumeration + 1);
    for at in 1..=work.polls {
        let mut cursor = observed();
        let mut stop = StopOnce { polls: 0, at };
        assert!(cursor.pull(&mut stop).is_none());
        assert_eq!(stop.polls, at);
        assert_eq!(drain(cursor), expected, "stop at poll {at}");
    }
}
