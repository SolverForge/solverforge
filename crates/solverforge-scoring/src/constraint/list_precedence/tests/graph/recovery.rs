use super::*;

#[test]
fn cycle_retraction_recovers_cached_acyclic_state_without_graph_rebuild() {
    for n in [64usize, 4097] {
        let mut times = vec![1; n];
        times[n - 2..].fill(2);
        let local = [(0, 1), (1, 2)];
        let distant = (n - 2, n - 1);
        let mut state = graph_state(n, times.to_vec(), &local);

        // Move the latest finish away from the cycle, then drop it after recovery.
        for add in [true, false] {
            let mut change = RouteChange::default();
            if add {
                assert!(state.add_edge(distant));
                change.added_edges.push(distant);
            } else {
                assert!(state.remove_edge(distant));
                change.removed_edges.push(distant);
            }
            state.finish_reads = 0;
            assert_eq!(
                state.refresh_graph_after_route_change(&mut change),
                GraphRefreshKind::Incremental { visited: 1 }
            );
            assert!((1..=2 * (1 + n.ilog2() as usize)).contains(&state.finish_reads));

            if add {
                let mut cycle = RouteChange::default();
                assert!(state.add_edge((2, 0)));
                cycle.added_edges.push((2, 0));
                state.finish_reads = 0;
                assert_eq!(
                    state.refresh_graph_after_route_change(&mut cycle),
                    GraphRefreshKind::CycleDetected
                );
                assert_eq!(state.probe_visits, 2);
                assert_eq!(state.cycle_penalty, n);
                assert_eq!(state.makespan, 0);

                let mut undo = RouteChange::default();
                assert!(state.remove_edge((2, 0)));
                undo.removed_edges.push((2, 0));
                assert_eq!(
                    state.refresh_graph_after_route_change(&mut undo),
                    GraphRefreshKind::CycleRecovered
                );
                assert_eq!(state.probe_visits, 0);
                assert_eq!(state.finish_reads, 0);
            }

            let mut edges = local.to_vec();
            if add {
                edges.push(distant);
            }
            let rebuilt = graph_state(n, times.to_vec(), &edges);
            assert_eq!(state.cycle_penalty, 0);
            assert_eq!(state.edge_counts, rebuilt.edge_counts);
            assert_eq!(state.earliest, rebuilt.earliest);
            assert_eq!(state.finishes, rebuilt.finishes);
            assert_eq!(state.finish_maxima, rebuilt.finish_maxima);
            assert_eq!(state.makespan, rebuilt.makespan);
        }
    }
}
