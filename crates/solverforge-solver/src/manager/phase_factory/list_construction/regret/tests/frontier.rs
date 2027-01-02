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
        let order = topological_order(
            &graph.successors,
            &mut graph.predecessor_counts.to_vec(),
            |_| {},
            || false,
        )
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
                    let counts = graph.predecessor_counts.as_ptr();
                    let (walk, fits) = frontier_order(
                        &mut graph,
                        &owners,
                        Vec::from(initial.map(|n| n + 1)),
                        budget,
                        || false,
                    )
                    .unwrap();
                    assert_eq!(walk, order);
                    assert_eq!(
                        fits,
                        budget == trials,
                        "graph {mask} owners {owners:?} lengths {initial:?}"
                    );
                    assert_eq!(graph.predecessor_counts, [0; 4]);
                    downstream_durations(
                        &graph.successors,
                        vec![1; 4],
                        |_, d| d,
                        |to| graph.predecessor_counts[to] += 1,
                        &walk,
                        || false,
                    )
                    .unwrap();
                    assert_eq!(graph.predecessor_counts.as_ptr(), counts);
                    for (to, &count) in graph.predecessor_counts.iter().enumerate() {
                        assert_eq!(
                            count,
                            graph
                                .successors
                                .iter()
                                .filter(|row| row.contains(&to))
                                .count()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn frontier_cancellation_does_not_select_a_fallback() {
    const N: usize = GENERATION_POLL_INTERVAL + 1;
    let mut graph = PrecedenceGraph {
        successors: vec![vec![]; N],
        predecessor_counts: vec![0; N],
        durations: vec![1; N],
    };
    let mut polls = 0;
    assert_eq!(
        frontier_order(&mut graph, &[0; N], vec![1], 3, || {
            polls += 1;
            // Owner setup, then two chunks of the topological walk.
            polls == 3
        }),
        None
    );
    assert_eq!(polls, 3);
}

#[test]
fn sparse_frontier_stops_during_source_rank_initialization() {
    use super::super::super::ListRegretInsertionPhase;
    use crate::builder::context::bind_runtime_list_source;
    use crate::test_utils::TestSolution;
    use std::cell::Cell;

    const LAST: usize = GENERATION_POLL_INTERVAL * 2;
    let solution = TestSolution::new();
    let access = ListRegretInsertionPhase::<TestSolution, usize>::new(
        |_| LAST + 1,
        |_| Vec::new(),
        |_| 1,
        |_, _| 0,
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, index| index,
        |_, element| *element,
        0,
    )
    .with_precedence_hooks(Some(|_, _| 7), Some(|_, _, _| {}));
    let (source, _) = bind_runtime_list_source(&access, &solution)
        .unwrap()
        .into_parts();
    let polls = Cell::new(0);
    let entries = [LAST];
    ranked_durations(&access, &solution, &source, &entries, || {
        polls.set(polls.get() + 1);
        false
    })
    .unwrap();
    let cut = polls.get() + 2;
    polls.set(0);
    let ranks = precedence_downstream_by_source(&access, &solution, &source, &entries, || {
        polls.set(polls.get() + 1);
        polls.get() == cut
    });
    assert!(ranks.is_none());
    assert_eq!(polls.get(), cut);
    let ranks =
        precedence_downstream_by_source(&access, &solution, &source, &entries, || false).unwrap();
    assert_eq!(ranks[LAST], 7);
    assert!(ranks[..LAST].iter().all(|&rank| rank == 0));
}

#[test]
fn dispatch_stops_during_owner_setup_before_reading_live_owners() {
    let graph = PrecedenceGraph {
        successors: vec![vec![]],
        predecessor_counts: vec![0],
        durations: vec![1],
    };
    let mut polls = 0;
    dispatch_ready(
        graph,
        ReadyOrder {
            topological: &[0],
            keys: &[0],
        },
        GENERATION_POLL_INTERVAL * 4,
        &mut (),
        |_| {
            polls += 1;
            // Three single-entry passes, then the third owner chunk.
            polls == 6
        },
        |_, _| panic!("cancelled setup reached owner lookup"),
        |_, _, _| panic!("cancelled setup committed"),
    );
    assert_eq!(polls, 6);
}

#[test]
fn dispatch_observes_cancellation_inside_a_wide_ready_set() {
    const LEN: usize = GENERATION_POLL_INTERVAL + 1;
    // Two chunks each for downstream storage, duration walk, predecessor
    // times and initial ready entries, plus one owner chunk.
    const SETUP: usize = 4 * 2 + 1;
    for cut in [SETUP, SETUP + 2, SETUP + 3, SETUP + 4, usize::MAX] {
        let graph = PrecedenceGraph {
            successors: vec![vec![]; LEN],
            predecessor_counts: vec![0; LEN],
            durations: vec![1; LEN],
        };
        let mut polls = 0;
        let mut commits = 0;
        dispatch_ready(
            graph,
            ReadyOrder {
                topological: &(0..LEN).collect::<Vec<_>>(),
                keys: &[0; LEN],
            },
            1,
            &mut commits,
            |_| {
                polls += 1;
                polls == cut
            },
            |_, _| Some(0),
            |count, _, _| *count += 1,
        );
        // One extra wide scan poll, then scan and commit per entry.
        assert_eq!(polls, cut.min(SETUP + 2 * LEN + 1));
        assert_eq!(
            commits,
            match cut {
                usize::MAX => LEN,
                n if n == SETUP + 4 => 1,
                _ => 0,
            }
        );
    }
}

#[test]
fn dispatch_preserves_priority_and_source_ties_across_ready_removal() {
    let mut graph = PrecedenceGraph {
        successors: vec![vec![], vec![3], vec![], vec![], vec![]],
        predecessor_counts: vec![0, 0, 0, 1, 0],
        durations: vec![1; 5],
    };
    let (walk, fits) =
        frontier_order(&mut graph, &[0, 1, 0, 1, 0], vec![1; 2], 0, || false).unwrap();
    assert!(!fits);
    let mut order = Vec::new();
    dispatch_ready(
        graph,
        ReadyOrder {
            topological: &walk,
            keys: &[1, 9, 0, 0, 0],
        },
        2,
        &mut order,
        |_| false,
        |_, index| Some([0, 1, 0, 1, 0][index]),
        |order, index, owner| order.push((index, owner)),
    );
    assert_eq!(order, [(1, 1), (2, 0), (3, 1), (4, 0), (0, 0)]);
}

#[test]
fn dispatch_ranks_ready_entries_by_their_live_owner_after_commit() {
    let mut graph = PrecedenceGraph {
        successors: vec![vec![]; 3],
        predecessor_counts: vec![0; 3],
        durations: vec![3, 2, 1],
    };
    let owners = [0, 1, 1];
    let (walk, fits) = frontier_order(&mut graph, &owners, vec![1; 2], 0, || false).unwrap();
    assert!(!fits);
    let mut order = Vec::new();
    dispatch_ready(
        graph,
        ReadyOrder {
            topological: &walk,
            keys: &[0; 3],
        },
        2,
        &mut order,
        |_| false,
        |order, index| {
            // Entry 1 moves to the busy owner, so entry 2 can start first.
            if index == 1 && !order.is_empty() {
                Some(0)
            } else {
                Some(owners[index])
            }
        },
        |order, index, owner| order.push((index, owner)),
    );
    assert_eq!(order, [(0, 0), (2, 1), (1, 0)]);
}

#[test]
fn dispatch_reopens_blocked_predecessors_before_releasing_successors() {
    let mut graph = PrecedenceGraph {
        successors: vec![vec![2], vec![], vec![]],
        predecessor_counts: vec![0, 0, 1],
        durations: vec![1; 3],
    };
    let (walk, fits) = frontier_order(&mut graph, &[0; 3], vec![1; 2], 0, || false).unwrap();
    assert!(!fits);
    let mut order = Vec::new();
    dispatch_ready(
        graph,
        ReadyOrder {
            topological: &walk,
            keys: &[0; 3],
        },
        2,
        &mut order,
        |_| false,
        |order, index| match index {
            0 if order.is_empty() => None,
            0 => Some(1),
            2 => {
                assert_eq!(order.len(), 2);
                Some(0)
            }
            _ => Some(0),
        },
        |order, index, owner| order.push((index, owner)),
    );
    assert_eq!(order, [(1, 0), (0, 1), (2, 0)]);
}

#[test]
fn dense_precedence_edges_poll_even_with_two_vertices() {
    let edges = GENERATION_POLL_INTERVAL * 2;
    let successors = vec![vec![1; edges], vec![]];
    let counts = [0, edges];
    let mut polls = 0;
    assert!(topological_order(
        &successors,
        &mut { counts },
        |_| {},
        || {
            polls += 1;
            polls == 2
        }
    )
    .is_none());
    let order = topological_order(&successors, &mut { counts }, |_| {}, || false).unwrap();
    assert_eq!(order, [0, 1]);
    let mut polls = 0;
    assert!(downstream_durations(
        &successors,
        vec![3, 5],
        |_, d| d,
        |_| {},
        &order,
        || {
            polls += 1;
            polls == 2
        }
    )
    .is_none());
    assert_eq!(
        downstream_durations(&successors, vec![3, 5], |_, d| d, |_| {}, &order, || false).unwrap(),
        [8, 5]
    );
}
