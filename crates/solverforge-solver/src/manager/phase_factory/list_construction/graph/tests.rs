use super::{source_positions, GENERATION_POLL_INTERVAL as CHUNK};

#[test]
fn sparse_frontier_interrupts_source_setup_before_reading_any_duration() {
    assert!(source_positions(usize::MAX, &mut || true).is_none());
    let mut polls = 0;
    assert!(source_positions(4 * CHUNK + 1, &mut || {
        polls += 1;
        polls == 3
    })
    .is_none());
    assert_eq!(polls, 3);
    for count in [0, 1, CHUNK, CHUNK + 1, 4 * CHUNK + 1] {
        let positions = source_positions(count, &mut || false).unwrap();
        assert_eq!(positions, vec![usize::MAX; count]);
    }
}

#[test]
fn dense_successor_hook_polls_before_indexing_the_returned_row() {
    use super::super::regret::ListRegretInsertionPhase;
    use super::build_precedence_graph;
    use crate::builder::context::bind_runtime_list_source;
    use crate::test_utils::TestSolution;

    let solution = TestSolution::new();
    let access = ListRegretInsertionPhase::<TestSolution, usize>::new(
        |_| 3,
        |_| Vec::new(),
        |_| 1,
        |_, _| 0,
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, index| index,
        |_, element| *element,
        0,
    )
    .with_precedence_hooks(
        Some(|_, element| *element + 1),
        Some(|_, element, row| {
            if *element == 0 {
                row.extend([2, 1].into_iter().cycle().take(CHUNK));
            }
        }),
    );
    let (source, entries) = bind_runtime_list_source(&access, &solution)
        .unwrap()
        .into_parts();
    let mut polls = 0;
    // Vertex setup, row setup, dense hook return, then the next vertex.
    let cancelled = build_precedence_graph(&access, &solution, &source, &entries, || {
        polls += 1;
        polls == 4
    });
    assert!(cancelled.is_none());
    assert_eq!(polls, 4);
    let graph = build_precedence_graph(&access, &solution, &source, &entries, || false).unwrap();
    assert_eq!(graph.successors[0], [2, 1].repeat(CHUNK / 2));
    assert_eq!(graph.predecessor_counts, [0, CHUNK / 2, CHUNK / 2]);
    assert_eq!(graph.durations, [1, 2, 3]);
}
