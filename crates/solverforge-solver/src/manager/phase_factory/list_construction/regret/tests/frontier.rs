use super::*;

#[test]
fn frontier_budget_matches_explicit_ready_slot_counts() {
    let edges = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
    for mask in 0..1usize << edges.len() {
        let mut graph = PrecedenceGraph {
            successors: vec![vec![]; 4],
            predecessor_counts: vec![0; 4],
            durations: vec![1; 4],
        };
        for (bit, &(a, b)) in edges.iter().enumerate() {
            if mask & (1 << bit) != 0 {
                graph.successors[a].push(b);
                graph.predecessor_counts[b] += 1;
            }
        }
        let order = topological_order(&graph.successors, graph.predecessor_counts.to_vec(), || {
            false
        })
        .unwrap();
        for assignment in 0..16usize {
            let owners = [0, 1, 2, 3].map(|i| (assignment >> i) & 1usize);
            for initial in [[0, 0], [3, 7], [11, 0]] {
                let mut placed = [false; 4];
                let mut lengths = initial;
                let mut trials = 0;
                for &next in &order {
                    for node in 0..4 {
                        if !placed[node]
                            && graph
                                .successors
                                .iter()
                                .enumerate()
                                .all(|(i, targets)| placed[i] || !targets.contains(&node))
                        {
                            trials += lengths[owners[node]] + 1;
                        }
                    }
                    placed[next] = true;
                    lengths[owners[next]] += 1;
                }
                for budget in [trials - 1, trials] {
                    assert_eq!(
                        frontier_fits_budget(
                            &graph,
                            &order,
                            &owners,
                            initial.map(|n| n + 1).to_vec(),
                            budget,
                            || false
                        ),
                        Some(budget == trials),
                        "graph {mask} owners {owners:?} lengths {initial:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn frontier_cancellation_does_not_select_a_fallback() {
    let graph = PrecedenceGraph {
        successors: vec![vec![]; 3],
        predecessor_counts: vec![0; 3],
        durations: vec![1; 3],
    };
    let mut polls = 0;
    assert_eq!(
        frontier_fits_budget(&graph, &[2, 1, 0], &[0; 3], vec![1], 3, || {
            polls += 1;
            polls == 2
        }),
        None
    );
    assert_eq!(polls, 2);
}

#[test]
fn dispatch_observes_cancellation_inside_a_wide_ready_set() {
    const LEN: usize = GENERATION_POLL_INTERVAL + 1;
    for cut in [2, 4, usize::MAX] {
        let graph = PrecedenceGraph {
            successors: vec![vec![]; LEN],
            predecessor_counts: vec![0; LEN],
            durations: vec![1; LEN],
        };
        let mut polls = 0;
        let order = precedence_dispatch_order(
            graph,
            &(0..LEN).collect::<Vec<_>>(),
            &[0; LEN],
            1,
            &[0; LEN],
            || {
                polls += 1;
                polls == cut
            },
        );
        // Two downstream polls, then only the first ready scan spans two intervals.
        assert_eq!(polls, cut.min(LEN + 3));
        assert_eq!(order.is_none(), cut != usize::MAX);
    }
}

#[test]
fn dispatch_preserves_priority_and_source_ties_across_ready_removal() {
    let graph = PrecedenceGraph {
        successors: vec![vec![], vec![3], vec![], vec![], vec![]],
        predecessor_counts: vec![0, 0, 0, 1, 0],
        durations: vec![1; 5],
    };
    let order = precedence_dispatch_order(
        graph,
        &[4, 2, 1, 0, 3],
        &[0, 1, 0, 1, 0],
        2,
        &[1, 9, 0, 0, 0],
        || false,
    );
    assert_eq!(order.unwrap(), [(1, 1), (2, 0), (3, 1), (4, 0), (0, 0)]);
}

#[test]
fn dense_precedence_edges_poll_even_with_two_vertices() {
    let edges = GENERATION_POLL_INTERVAL * 2;
    let successors = vec![vec![1; edges], vec![]];
    let counts = [0, edges];
    let mut polls = 0;
    assert!(topological_order(&successors, counts.to_vec(), || {
        polls += 1;
        polls == 2
    })
    .is_none());
    let order = topological_order(&successors, counts.to_vec(), || false).unwrap();
    assert_eq!(order, [0, 1]);
    let mut polls = 0;
    assert!(downstream_durations(&successors, &[3, 5], &order, || {
        polls += 1;
        polls == 2
    })
    .is_none());
    assert_eq!(
        downstream_durations(&successors, &[3, 5], &order, || false).unwrap(),
        [8, 5]
    );
}
