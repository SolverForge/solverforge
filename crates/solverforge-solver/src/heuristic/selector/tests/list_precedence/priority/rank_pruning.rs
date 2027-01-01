use super::*;
use crate::heuristic::selector::precedence_route::build_precedence_route_graph;

#[test]
fn forward_arc_after_backward_arc_matches_rebuilt_schedule() {
    // Route positions determine relative ranks, not the task IDs. The other
    // machine supplies a path from position 1 through tasks 5 and 6 to 4.
    let route = [4, 1, 3, 0, 2];
    for overlap in [false, true] {
        let tasks = (0..7)
            .map(|id| Task {
                duration: 1,
                next: match id {
                    1 => Some(5),
                    6 => Some(2),
                    3 if overlap => Some(0),
                    _ => None,
                },
            })
            .collect();
        let mut plan =
            create_director(tasks, vec![route.to_vec(), vec![5, 6]]).into_working_solution();
        assert!(makespan(&plan).is_some());
        let mut graph = build_precedence_route_graph(
            &plan,
            &[0, 1, 2, 3, 4, 5, 6],
            successors,
            entity_count,
            list_len,
            list_get,
        );

        // In position coordinates, 3 -> 0 is safe alone. The next added
        // arc 0 -> 2 closes the cycle only if fixed 2 -> 3 survives removal
        // of the matching route edge. Reuse the original graph across trials.
        for (permutation, cyclic) in [
            ([3, 0, 2, 1, 4], overlap),
            ([1, 0, 2, 3, 4], false),
            ([4, 0, 1, 2, 3], true),
            ([0, 2, 1, 3, 4], false),
        ] {
            plan.machines[0].tasks = permutation.map(|pos| route[pos]).into();
            let rebuilt = makespan(&plan).is_none();
            assert_eq!(rebuilt, cyclic, "{permutation:?}, overlap={overlap}");
            assert_eq!(
                graph.intra_list_permutation_introduces_cycle(0, 0, route.len(), &permutation),
                rebuilt,
                "{permutation:?}, overlap={overlap}"
            );
        }
    }
}
