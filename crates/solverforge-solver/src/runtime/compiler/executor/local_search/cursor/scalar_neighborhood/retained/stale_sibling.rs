use super::*;

#[test]
fn taking_pair_invalidates_sibling_after_preview_closes() {
    let (plan, registry, pulls) = pair_fixture(RuntimeScalarSlot::Dynamic(slot()));
    let mut provider_state = ProviderExecutionState::default();
    let mut resources = provider_state.bind(&registry, Default::default());
    let mut director = scalar_director(vec![Some(0); 2], vec![0, 1, 2]);
    let mut graph = RuntimeNeighborhoodComposition::<Plan, usize, Meter, Meter>::new();
    let flat = |leaf, order| {
        Node::Flat(RuntimeNeighborhoodFlat::new(
            vec![leaf],
            UnionSelectionOrder::Sequential,
            order,
            None,
        ))
    };
    let left = graph.push(flat(
        RuntimeNeighborhoodLeaf::Scalar(compiled_leaf(Spec::Change {
            value_candidate_limit: None,
        })),
        SelectionOrder::Original,
    ));
    let right = graph.push(flat(
        RuntimeNeighborhoodLeaf::Provider(RuntimeProviderNeighborhoodLeaf::new(plan, false)),
        SelectionOrder::Random,
    ));
    graph.push(Node::Cartesian {
        left,
        right,
        require_hard_improvement: false,
    });
    let mut state = RuntimeNeighborhoodState::new(graph);
    let mut cursor = state.open_cursor_with_resources(&mut resources, &director, draws(2, [1, 1]));
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    let second = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(pulls.load(Ordering::SeqCst), 1);
    let next_row = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    assert_eq!(pulls.load(Ordering::SeqCst), 2);
    assert!(cursor.candidate(second).is_some());
    let winner = cursor.take_candidate(first);
    assert!(cursor.candidate(first).is_none());
    assert!(cursor.candidate(second).is_none());
    assert!(cursor.candidate(next_row).is_some());
    assert!(!cursor.release_candidate(first));
    assert!(
        !cursor.release_candidate(second),
        "taking the shared prefix already invalidated this sibling"
    );
    assert!(cursor.release_candidate(next_row));
    drop(winner);
}
