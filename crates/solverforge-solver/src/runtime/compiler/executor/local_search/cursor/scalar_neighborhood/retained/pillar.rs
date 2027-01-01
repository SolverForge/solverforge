use super::*;

fn pointers((left, right): (&[usize], &[usize])) -> [*const usize; 2] {
    assert!(left.len() >= 2 && right.len() >= 2);
    [left.as_ptr(), right.as_ptr()]
}
fn rows(mov: &RuntimeNeighborhoodMove<'_, Plan, usize, Meter, Meter>) -> [*const usize; 2] {
    let RuntimeNeighborhoodMove::Scalar(swap) = mov else {
        panic!("expected a pillar swap")
    };
    pointers(swap.entity_slices())
}

fn change_then_swap() -> RuntimeNeighborhoodState<Plan, usize, Meter, Meter> {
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
    RuntimeNeighborhoodState::new(graph)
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
    let mut state = change_then_swap();
    let mut cursor =
        state.open_cursor_with_resources(&mut resources, &director, MoveStreamContext::default());
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    let CompositionView::Sequential(pair) = cursor.candidate(first).unwrap() else {
        panic!()
    };
    let original = pointers(pair.leaf(1).entity_parts());
    // Each row has two alternative values. Each preview opens exactly one
    // swap: the two non-singleton pillars, even when a row moves to 2.
    for _ in 1..initial.len() * 2 {
        let next = cursor
            .next_candidate_with_resources(&mut director, &mut resources)
            .unwrap();
        let CompositionView::Sequential(pair) = cursor.candidate(next).unwrap() else {
            panic!()
        };
        for (a, b) in original
            .into_iter()
            .zip(pointers(pair.leaf(1).entity_parts()))
        {
            assert_ne!(a, b);
        }
        assert!(cursor.release_candidate(next));
        assert!(cursor.candidate(next).is_none());
    }
    assert!(cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .is_none());
    assert_eq!(values(&director), initial);
    assert_eq!(cursor.pillar_high_water(), 0);
    let trial = cursor.candidate(first).unwrap();
    let undo = trial.do_move(&mut director);
    // Row zero joins the ones before the two pillars exchange values.
    let changed = [0, 1, 1, 0, 0, 0].map(Some);
    assert_eq!(values(&director), changed);
    trial.undo_move(&mut director, undo);
    drop(trial);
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

#[test]
fn retained_pillar_swaps_share_rows_and_release_siblings_independently() {
    let registry =
        crate::RuntimeModel::new(vec![crate::VariableSlot::DynamicScalar(slot())]).into_providers();
    let mut provider = ProviderExecutionState::default();
    let mut resources = provider.bind(&registry, Default::default());
    let initial = [0, 0, 0, 1, 1, 1, 2, 2, 2].map(Some);
    let mut director = scalar_director(initial.into(), vec![0, 1, 2]);
    let scalar = RuntimeScalarSlot::Dynamic(slot());
    let values = |director: &ScoreDirector<Plan, ()>| {
        std::array::from_fn::<_, 9, _>(|i| {
            scalar
                .as_ref()
                .current_value(director.working_solution(), i)
        })
    };
    let mut state = change_then_swap();
    let mut cursor =
        state.open_cursor_with_resources(&mut resources, &director, MoveStreamContext::default());
    let storage = |candidate: CompositionView<
        '_,
        Plan,
        RuntimeNeighborhoodMove<'_, Plan, usize, Meter, Meter>,
    >| {
        let CompositionView::Sequential(pair) = candidate else {
            panic!("expected a change followed by a pillar swap")
        };
        pointers(pair.leaf(1).entity_parts())
    };
    let mut retained = None;
    // Every change leaves three pillars, drawn as AB, AC, BC in first-row order.
    for _ in 0..initial.len() * 2 {
        let [early, middle, late] = std::array::from_fn(|_| {
            cursor
                .next_candidate_with_resources(&mut director, &mut resources)
                .unwrap()
        });
        let [a, b] = storage(cursor.candidate(early).unwrap());
        let [other_a, c] = storage(cursor.candidate(middle).unwrap());
        assert!(a != b && b != c && a != c);
        assert_eq!(a, other_a);
        assert_eq!(storage(cursor.candidate(late).unwrap()), [b, c]);
        assert!(cursor.release_candidate(early));
        assert!(cursor.candidate(early).is_none());
        assert_eq!(storage(cursor.candidate(middle).unwrap()), [a, c]);
        assert_eq!(storage(cursor.candidate(late).unwrap()), [b, c]);
        assert!(cursor.release_candidate(late));
        assert!(cursor.candidate(late).is_none());
        assert_eq!(storage(cursor.candidate(middle).unwrap()), [a, c]);
        if let Some((id, original)) = retained {
            assert!(cursor.release_candidate(middle));
            assert_eq!(storage(cursor.candidate(id).unwrap()), original);
        } else {
            retained = Some((middle, [a, c]));
        }
    }
    assert!(cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .is_none());
    assert_eq!(values(&director), initial);
    assert_eq!(cursor.pillar_high_water(), 2);
    let (id, original) = retained.unwrap();
    let trial = cursor.candidate(id).unwrap();
    let undo = trial.do_move(&mut director);
    // Row zero joins the ones, making them the first pillar, then swaps with the twos.
    let changed = [2, 0, 0, 2, 2, 2, 1, 1, 1].map(Some);
    assert_eq!(values(&director), changed);
    trial.undo_move(&mut director, undo);
    drop(trial);
    assert_eq!(values(&director), initial);
    let winner = cursor.take_candidate(id);
    drop(cursor);
    let RuntimeNeighborhoodMove::Sequential(pair) = &winner else {
        panic!()
    };
    assert_eq!(rows(&pair.children()[1]), original);
    winner.do_move(&mut director);
    assert_eq!(values(&director), changed);
}
