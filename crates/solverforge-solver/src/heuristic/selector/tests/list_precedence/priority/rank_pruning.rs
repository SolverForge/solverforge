use super::*;
use crate::heuristic::selector::precedence_route::CYCLE_DFS_VISITS;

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

#[test]
fn cached_backward_probe_stops_inside_the_path_and_retries_the_same_change() {
    struct StopOnPath;
    impl crate::stats::choice::Observe for StopOnPath {
        fn stopped(&mut self) -> bool {
            CYCLE_DFS_VISITS.get() >= 32
        }
    }

    let len = 512;
    let d = create_director(
        vec![
            Task {
                duration: 1,
                next: None
            };
            len
        ],
        vec![(0..len).collect()],
    );
    let mut cursor = observed_cursor(d.working_solution(), MoveStreamContext::default());
    // Warm the ranks and consume the adjacent and first-endpoint tiers.
    for _ in 0..(len - 1) + (len - 2) {
        cursor.pull(&mut ()).unwrap();
    }
    // Moving the last task to the front adds last -> 0. The return
    // search follows the entire prefix until the removed final join.
    CYCLE_DFS_VISITS.set(0);
    assert!(cursor.pull(&mut StopOnPath).is_none());
    assert!((32..=64).contains(&CYCLE_DFS_VISITS.replace(0)));
    for destination in [0, 1] {
        let candidate = cursor.pull(&mut ()).unwrap();
        assert!(matches!(candidate, ListMoveUnion::ListChange(m)
            if m.source_position() == len - 1 && m.dest_position() == destination));
        assert_eq!(CYCLE_DFS_VISITS.replace(0), len - 1 - destination);
    }
}

#[test]
fn interrupted_rank_pass_cannot_publish_partial_ranks() {
    struct Cut(usize);
    impl crate::stats::choice::Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.0 -= 1;
            self.0 == 0
        }
    }

    let nodes: Vec<_> = (0..128).collect();
    let d = create_director(
        nodes
            .iter()
            .map(|&id| Task {
                duration: 1,
                next: (id == 126).then_some(127),
            })
            .collect(),
        vec![(0..nodes.len()).collect()],
    );
    let mut graph = build_precedence_route_graph(
        d.working_solution(),
        &nodes,
        successors,
        entity_count,
        list_len,
        list_get,
    );
    // Stop first during initialization, then during Kahn's pass. A stale
    // maximal rank for node 96 would let its DFS run through the suffix.
    for cut in [64, 192] {
        assert_eq!(graph.observed_swap(0, 96, 97, &mut Cut(cut)), None);
    }
    CYCLE_DFS_VISITS.set(0);
    assert!(!graph.intra_list_swap_introduces_cycle(0, 96, 97));
    assert_eq!(CYCLE_DFS_VISITS.replace(0), 1);
    // The pinned final edge survives removal, closing the long return path.
    assert!(graph.intra_list_change_introduces_cycle(0, 127, 0));
    assert_eq!(CYCLE_DFS_VISITS.replace(0), nodes.len());
}
