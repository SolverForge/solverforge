use super::*;

// The fixture's entity class and variable IDs are both zero, so the slot
// contributes no bits to the scalar ruin selection salt.
fn repeated_draws() -> MoveStreamContext {
    (0..4096)
        .map(|seed| {
            MoveStreamContext::new(7, seed, None).with_selection_order(SelectionOrder::Random)
        })
        .find(|context| {
            (0..3).all(|offset| context.selection_index(offset, 3, 0x5CA1_A2C0_7A11_0001) == 1)
        })
        .expect("three draws of the middle ruin batch")
}

fn storage(
    candidate: CompositionView<'_, Plan, RuntimeNeighborhoodMove<'_, Plan, usize, Meter, Meter>>,
) -> *const usize {
    let mov = match candidate {
        CompositionView::Borrowed(mov) => mov.direct(),
        CompositionView::Sequential(pair) => pair.second(),
    };
    let RuntimeNeighborhoodMove::Scalar(ruin) = mov else {
        panic!("expected a resolved scalar draw")
    };
    assert_eq!(ruin.telemetry_label(), "runtime_scalar_ruin_recreate");
    assert_eq!(ruin.entity_indices().len(), 3);
    ruin.entity_indices().as_ptr()
}

#[test]
fn random_ruin_draws_share_one_buffer_through_release_and_cartesian_retention() {
    for cartesian in [false, true] {
        let registry = crate::RuntimeModel::new(vec![crate::VariableSlot::DynamicScalar(slot())])
            .into_providers();
        let mut provider_state = ProviderExecutionState::default();
        let mut resources = provider_state.bind(&registry, Default::default());
        let mut director = scalar_director(vec![Some(2); 3], vec![0, 1, 2]);
        let scalar = RuntimeScalarSlot::Dynamic(slot());
        let values = |d: &ScoreDirector<Plan, ()>| {
            [0, 1, 2].map(|i| scalar.as_ref().current_value(d.working_solution(), i))
        };
        let mut graph = RuntimeNeighborhoodComposition::<Plan, usize, Meter, Meter>::new();
        let flat = |spec, order| {
            Node::Flat(RuntimeNeighborhoodFlat::new(
                vec![RuntimeNeighborhoodLeaf::Scalar(compiled_leaf(spec))],
                UnionSelectionOrder::Sequential,
                order,
                None,
            ))
        };
        let left = cartesian.then(|| {
            graph.push(flat(
                Spec::Change {
                    value_candidate_limit: None,
                },
                SelectionOrder::Original,
            ))
        });
        let right = graph.push(flat(
            Spec::RuinRecreate {
                min_ruin_count: 3,
                max_ruin_count: 3,
                moves_per_step: 3,
                value_candidate_limit: None,
                recreate_heuristic_type: RecreateHeuristicType::FirstFit,
            },
            SelectionOrder::Random,
        ));
        if let Some(left) = left {
            graph.push(Node::Cartesian {
                left,
                right,
                require_hard_improvement: false,
            });
        }
        let mut state = RuntimeNeighborhoodState::new(graph);
        let mut cursor =
            state.open_cursor_with_resources(&mut resources, &director, repeated_draws());
        let first = cursor
            .next_candidate_with_resources(&mut director, &mut resources)
            .unwrap();
        let original = storage(cursor.candidate(first).unwrap());
        let retained = cursor
            .next_candidate_with_resources(&mut director, &mut resources)
            .unwrap();
        assert_ne!(first, retained);
        assert_eq!(storage(cursor.candidate(retained).unwrap()), original);
        assert!(cursor.release_candidate(first));
        assert!(!cursor.release_candidate(first));
        let last = cursor
            .next_candidate_with_resources(&mut director, &mut resources)
            .unwrap();
        assert_ne!(last, first);
        assert_ne!(last, retained);
        assert!(cursor.candidate(first).is_none());
        assert_eq!(storage(cursor.candidate(last).unwrap()), original);
        assert!(cursor.release_candidate(last));
        assert!(cursor.candidate(last).is_none());
        let next = cursor.next_candidate_with_resources(&mut director, &mut resources);
        if cartesian {
            // Advancing the left preview closes the original right opening.
            let next = next.unwrap();
            assert_ne!(storage(cursor.candidate(next).unwrap()), original);
            assert!(cursor.release_candidate(next));
        } else {
            assert!(next.is_none());
        }
        let trial = cursor.candidate(retained).unwrap();
        assert_eq!(storage(cursor.candidate(retained).unwrap()), original);
        assert_eq!(values(&director), [Some(2); 3]);
        let undo = trial.do_move(&mut director);
        assert_eq!(values(&director), [Some(0); 3]);
        trial.undo_move(&mut director, undo);
        drop(trial);
        assert_eq!(values(&director), [Some(2); 3]);
        let winner = cursor.take_candidate(retained);
        assert!(cursor.candidate(retained).is_none());
        drop(cursor);
        let ruin = match &winner {
            RuntimeNeighborhoodMove::Sequential(pair) => &pair.children()[1],
            mov => mov,
        };
        assert_eq!(ruin.entity_indices().as_ptr(), original);
        winner.do_move(&mut director);
        assert_eq!(values(&director), [Some(0); 3]);
    }
}
