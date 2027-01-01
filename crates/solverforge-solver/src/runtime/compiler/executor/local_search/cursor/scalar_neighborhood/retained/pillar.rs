use super::*;

fn rows(mov: &RuntimeNeighborhoodMove<'_, Plan, usize, Meter, Meter>) -> [*const usize; 2] {
    let RuntimeNeighborhoodMove::Scalar(swap) = mov else {
        panic!("expected a pillar swap")
    };
    let (left, right) = swap.entity_slices();
    assert!(left.len() >= 2 && right.len() >= 2);
    [left.as_ptr(), right.as_ptr()]
}

#[test]
fn pillar_swap_winner_keeps_both_windows_after_its_preview_closes() {
    let registry =
        crate::RuntimeModel::new(vec![crate::VariableSlot::DynamicScalar(slot())]).into_providers();
    let mut provider = ProviderExecutionState::default();
    let mut resources = provider.bind(&registry, Default::default());
    let initial = [0, 0, 0, 1, 1, 1].map(Some);
    let mut director = scalar_director(initial.into(), vec![0, 1, 2]);
    let scalar = RuntimeScalarSlot::Dynamic(slot());
    let values = |director: &ScoreDirector<Plan, ()>| {
        std::array::from_fn::<_, 6, _>(|i| {
            scalar
                .as_ref()
                .current_value(director.working_solution(), i)
        })
    };
    let mut graph = RuntimeNeighborhoodComposition::<Plan, usize, Meter, Meter>::new();
    let flat = |spec| {
        Node::Flat(RuntimeNeighborhoodFlat::new(
            vec![RuntimeNeighborhoodLeaf::Scalar(compiled_leaf(spec))],
            UnionSelectionOrder::Sequential,
            SelectionOrder::Original,
            None,
        ))
    };
    let left = graph.push(flat(Spec::Change {
        value_candidate_limit: None,
    }));
    let right = graph.push(flat(Spec::PillarSwap {
        minimum_sub_pillar_size: 0,
        maximum_sub_pillar_size: 0,
    }));
    graph.push(Node::Cartesian {
        left,
        right,
        require_hard_improvement: false,
    });
    let mut state = RuntimeNeighborhoodState::new(graph);
    let mut cursor =
        state.open_cursor_with_resources(&mut resources, &director, MoveStreamContext::default());
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    let MoveCandidateRef::Sequential(pair) = cursor.candidate(first).unwrap() else {
        panic!()
    };
    let original = rows(pair.second());
    // Each row has two alternative values. Each preview opens exactly one
    // swap: the two non-singleton pillars, even when a row moves to 2.
    for _ in 1..initial.len() * 2 {
        let next = cursor
            .next_candidate_with_resources(&mut director, &mut resources)
            .unwrap();
        let MoveCandidateRef::Sequential(pair) = cursor.candidate(next).unwrap() else {
            panic!()
        };
        for (a, b) in original.into_iter().zip(rows(pair.second())) {
            assert_ne!(a, b);
        }
        assert!(cursor.release_candidate(next));
        assert!(cursor.candidate(next).is_none());
    }
    assert!(cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .is_none());
    assert_eq!(values(&director), initial);
    let trial = cursor.candidate(first).unwrap();
    let undo = trial.do_move(&mut director);
    // Row zero joins the ones before the two pillars exchange values.
    let changed = [0, 1, 1, 0, 0, 0].map(Some);
    assert_eq!(values(&director), changed);
    trial.undo_move(&mut director, undo);
    assert_eq!(values(&director), initial);
    let winner = cursor.take_candidate(first);
    drop(cursor);
    let RuntimeNeighborhoodMove::Sequential(pair) = &winner else {
        panic!()
    };
    assert_eq!(rows(&pair.children()[1]), original);
    winner.do_move(&mut director);
    assert_eq!(values(&director), changed);
}
