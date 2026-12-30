use super::*;

#[test]
fn graph_borrows_non_clone_nodes_for_fixed_edges() {
    use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
    #[derive(PartialEq)]
    struct Node(usize);

    let nodes = [Node(7), Node(3)];
    let graph = build_precedence_route_graph(
        &nodes,
        &nodes,
        |source, node, out| {
            assert!(source.iter().any(|entry| std::ptr::eq(entry, node)));
            if node.0 == 7 {
                out.push(Node(3));
            }
        },
        |_| 0,
        |_, _| unreachable!(),
        |_, _, _| unreachable!(),
    );
    assert_eq!(graph.fixed_successors(0), &[1]);
    assert!(graph.fixed_successors(1).is_empty());
}

#[test]
fn splice_probes_inspect_only_boundary_arcs() {
    use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
    let route: Vec<usize> = (0..512).collect();
    let mut graph = build_precedence_route_graph(
        &route,
        &route,
        |_, _, _| {},
        |_| 1,
        |r, _| r.len(),
        |r, _, i| r.get(i).copied(),
    );
    assert!(!graph.intra_sublist_change_introduces_cycle(0, 7, 120, 350));
    assert_eq!(graph.probed_edges(), (3, 3));
    assert!(!graph.intra_list_swap_introduces_cycle(0, 1, 510));
    assert_eq!(graph.probed_edges(), (4, 4));
    assert!(!graph.intra_sublist_swap_introduces_cycle(0, 350, 512, 0, 350));
    assert_eq!(graph.probed_edges(), (1, 1));
    assert!(!graph.intra_list_change_introduces_cycle(0, 10, 11));
    assert!(!graph.intra_list_reverse_introduces_cycle(0, 10, 14));
    assert_eq!(graph.probed_edges(), (5, 5));
    assert!(!graph.intra_list_permutation_introduces_cycle(0, 509, 512, &[2, 0, 1]));
    assert_eq!(graph.probed_edges(), (3, 3));
}

#[test]
fn separated_blocks_match_full_rebuild_with_fixed_edges() {
    use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
    let route: Vec<usize> = (0..7).collect();
    for from in 0..route.len() {
        for to in from + 1..route.len() {
            let mut graph = build_precedence_route_graph(
                &route,
                &route,
                |_, &task, out| {
                    if task == from {
                        out.push(to);
                    }
                },
                |_| 1,
                |r, _| r.len(),
                |r, _, i| r.get(i).copied(),
            );
            for a in 0..route.len() {
                for b in a + 1..route.len() {
                    for c in b..route.len() {
                        for d in c + 1..=route.len() {
                            let mut after = route.to_vec();
                            after[a..d].reverse();
                            after[a..a + d - c].reverse();
                            after[a + d - c..d - (b - a)].reverse();
                            after[d - (b - a)..d].reverse();
                            let pos = |i| after.iter().position(|&t| t == i).unwrap();
                            let cycle = pos(from) > pos(to);
                            let forward = graph.intra_sublist_swap_introduces_cycle(0, a, b, c, d);
                            assert_eq!(forward, cycle);
                            let reverse = graph.intra_sublist_swap_introduces_cycle(0, c, d, a, b);
                            assert_eq!(reverse, cycle);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn support_swaps_check_the_joint_cycle_in_each_owner_rotation() {
    use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
    // Reversing all three routes closes 1→0→3→2→5→4→1. Every
    // proper subset is acyclic, even though all fixed edges remain.
    let routes = [[0usize, 1], [2, 3], [4, 5]];
    let mut graph = build_precedence_route_graph(
        &routes,
        &[0, 1, 2, 3, 4, 5],
        |_, &task, out| {
            if task % 2 == 0 {
                out.push((task + 3) % 6);
            }
        },
        |r| r.len(),
        |r, i| r[i].len(),
        |r, i, j| r[i].get(j).copied(),
    );
    let mut swaps = [(0, 0, 1), (1, 0, 1), (2, 0, 1)];
    for _ in 0..3 {
        assert!(graph.multi_intra_list_swaps_introduce_cycle(&swaps));
        assert!(!graph.multi_intra_list_swaps_introduce_cycle(&swaps[..2]));
        assert!(!graph.multi_intra_list_swaps_introduce_cycle(&swaps[..1]));
        swaps.rotate_left(1);
    }
}

#[test]
fn support_swap_boundaries_match_rebuilt_routes() {
    use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
    let routes = [[0usize, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11]];
    let elements: Vec<_> = (0..12).collect();
    // Each fixed edge enters the next owner. A cycle exists exactly when
    // each incoming task can reach its outgoing task in the rebuilt route.
    for incoming in 0..4 {
        for outgoing in 0..4 {
            let mut graph = build_precedence_route_graph(
                &routes,
                &elements,
                |_, &task, out| {
                    if task % 4 == outgoing {
                        out.push((task / 4 + 1) % 3 * 4 + incoming);
                    }
                },
                |r| r.len(),
                |r, i| r[i].len(),
                |r, i, j| r[i].get(j).copied(),
            );
            for a in 0..3 {
                for b in 0..3 {
                    for c in 0..3 {
                        let swaps = [(0, a, a + 1), (1, b, b + 1), (2, c, c + 1)];
                        let mut rebuilt = routes;
                        for (owner, left, right) in swaps {
                            rebuilt[owner].swap(left, right);
                        }
                        let cycle = rebuilt.iter().all(|route| {
                            let pos = |i| route.iter().position(|t| t % 4 == i).unwrap();
                            pos(incoming) <= pos(outgoing)
                        });
                        assert_eq!(graph.multi_intra_list_swaps_introduce_cycle(&swaps), cycle);
                    }
                }
            }
        }
    }
}

#[test]
fn sublist_probe_matches_reinsertion_for_every_fixed_pair() {
    use crate::heuristic::selector::precedence_route::build_precedence_route_graph;
    let route: Vec<usize> = (0..7).collect();
    let n = route.len();
    for from in 0..n {
        for to in from + 1..n {
            let mut graph = build_precedence_route_graph(
                &route,
                &route,
                |_, &task, out| {
                    if task == from {
                        out.push(to);
                    }
                },
                |_| 1,
                |tasks, _| tasks.len(),
                |tasks, _, index| tasks.get(index).copied(),
            );
            for start in 0..n {
                for end in start + 1..=n {
                    for dest in 0..=n - (end - start) {
                        let mut after = route.to_vec();
                        let moved: Vec<_> = after.drain(start..end).collect();
                        after.splice(dest..dest, moved);
                        let position = |task| after.iter().position(|&t| t == task).unwrap();
                        assert_eq!(
                            graph.intra_sublist_change_introduces_cycle(0, start, end, dest),
                            position(from) > position(to),
                            "{from}->{to} {start}..{end} at {dest}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn list_precedence_selector_ignores_noncritical_route_arcs() {
    let director = create_director(
        vec![
            Task {
                duration: 3,
                next: Some(1),
            },
            Task {
                duration: 2,
                next: None,
            },
            Task {
                duration: 5,
                next: None,
            },
        ],
        vec![vec![0, 2], vec![1]],
    );
    let selector = selector();

    let moves = selector.iter_moves(&director).collect::<Vec<_>>();
    assert_eq!(moves.len(), 6);
    assert!(
        matches!(&moves[0], ListMoveUnion::ListChange(mov) if mov.source_entity_index() == 0 && mov.source_position() == 0 && mov.dest_position() == 2)
    );
    assert!(
        matches!(&moves[1], ListMoveUnion::ListChange(mov) if mov.source_entity_index() == 0 && mov.source_position() == 1 && mov.dest_position() == 0)
    );
    assert!(
        matches!(&moves[2], ListMoveUnion::ListSwap(mov) if mov.first_entity_index() == 0 && mov.first_position() == 0 && mov.second_position() == 1)
    );
    assert!(
        matches!(&moves[3], ListMoveUnion::ListReverse(mov) if mov.entity_index() == 0 && mov.start() == 0 && mov.end() == 2)
    );
    assert!(
        matches!(&moves[4], ListMoveUnion::ListRuin(mov) if mov.entity_index() == 0 && mov.element_indices() == [0, 1])
    );
    assert!(
        matches!(&moves[5], ListMoveUnion::ListPermute(mov) if mov.entity_index() == 0 && mov.start() == 0 && mov.end() == 2 && mov.permutation() == [1, 0])
    );
}

#[test]
fn list_precedence_selector_skips_moves_that_force_fixed_successor_cycles() {
    let director = create_director(
        vec![
            Task {
                duration: 1,
                next: Some(1),
            },
            Task {
                duration: 1,
                next: None,
            },
        ],
        vec![vec![0, 1]],
    );
    let selector = selector();

    let moves = selector.iter_moves(&director).collect::<Vec<_>>();
    assert_eq!(selector.size(&director), 1);
    assert_eq!(moves.len(), 1);
    assert!(
        matches!(&moves[0], ListMoveUnion::ListRuin(mov) if mov.entity_index() == 0 && mov.element_indices() == [0, 1])
    );
}

#[test]
fn list_precedence_sublist_destinations_use_route_coordinates() {
    let director = create_director(
        vec![
            Task {
                duration: 1,
                next: None,
            },
            Task {
                duration: 5,
                next: None,
            },
            Task {
                duration: 5,
                next: None,
            },
            Task {
                duration: 10,
                next: Some(1),
            },
        ],
        vec![vec![0, 1, 2], vec![3]],
    );
    let selector = selector();

    let moves = selector.iter_moves(&director).collect::<Vec<_>>();
    assert_eq!(moves.len(), selector.size(&director));
    assert!(moves.iter().any(
        |mov| matches!(mov, ListMoveUnion::SublistChange(mov) if mov.source_start() == 1 && mov.source_end() == 3 && mov.dest_position() == 0)
    ));
    assert!(moves.iter().all(|mov| match mov {
        ListMoveUnion::SublistChange(mov) => mov.source_start() != mov.dest_position(),
        _ => true,
    }));
}

#[test]
fn list_precedence_selector_emits_singleton_critical_node_relocations() {
    let director = create_director(
        vec![
            Task {
                duration: 3,
                next: Some(2),
            },
            Task {
                duration: 1,
                next: None,
            },
            Task {
                duration: 5,
                next: None,
            },
        ],
        vec![vec![0, 1], vec![2]],
    );
    let selector = selector();

    let moves = selector.iter_moves(&director).collect::<Vec<_>>();
    assert_eq!(moves.len(), selector.size(&director));
    assert!(moves.iter().any(
        |mov| matches!(mov, ListMoveUnion::ListChange(mov) if mov.source_entity_index() == 0 && mov.source_position() == 0 && mov.dest_position() == 2)
    ));
}

#[test]
fn list_precedence_selector_skips_cyclic_current_graph() {
    let director = create_director(
        vec![
            Task {
                duration: 1,
                next: Some(1),
            },
            Task {
                duration: 1,
                next: None,
            },
        ],
        vec![vec![1, 0]],
    );
    let selector = selector();

    assert_eq!(selector.size(&director), 0);
    assert_eq!(selector.iter_moves(&director).count(), 0);
}
