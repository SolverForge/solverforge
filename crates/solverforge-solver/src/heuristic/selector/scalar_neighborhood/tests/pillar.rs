use super::super::{
    RuntimeScalarCursorState, ScalarNeighborhoodLeaf, ScalarNeighborhoodSpec, Scan,
};
use crate::builder::RuntimeScalarSlot;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::scalar_neighborhood::tests::{scalar_director, slot};
use crate::heuristic::selector::snapshots::SnapshotStore;

#[test]
fn pillar_draws_preserve_the_first_rows_distinct_domain() {
    use solverforge_config::SelectionOrder::{Original, Random, Shuffled};
    let director = scalar_director(vec![Some(0); 3], vec![3, 0, 5, 3, 1, 5, 2, 4]);
    let solution = director.working_solution();
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarChange {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
            value_candidate_limit: None,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    for order in [Original, Random, Shuffled] {
        let context = super::MoveStreamContext::new(4, 17, None).with_selection_order(order);
        let mut cursor = leaf.view().open_cursor_with_context(&director, context);
        let mut work = ();
        let mut scan = Scan::new(&mut work);
        cursor.state.prepare(solution, &mut scan).unwrap();
        let RuntimeScalarCursorState::PillarChange(change) = &mut cursor.state else {
            unreachable!()
        };
        let canonical = [3, 5, 1, 2, 4];
        let mut expected = canonical;
        context.apply_selection_order(&mut expected, 0x5CA1_A2C0_711A_0002 ^ change.identity);
        for value in expected {
            assert_eq!(change.next_value(solution, &mut scan), Some(value));
            assert_eq!(change.current_values, canonical);
        }
        assert_eq!(change.next_value(solution, &mut scan), None);
    }
}

#[test]
fn single_destination_changes_transfer_full_pillars_without_step_storage() {
    use solverforge_config::SelectionOrder::{Original, Random, Shuffled};
    for (minimum, maximum) in [(0, 0), (2, 3)] {
        let leaf = ScalarNeighborhoodLeaf::from_spec(
            ScalarNeighborhoodSpec::PillarChange {
                minimum_sub_pillar_size: minimum,
                maximum_sub_pillar_size: maximum,
                value_candidate_limit: None,
            },
            RuntimeScalarSlot::Dynamic(slot()),
            None,
        )
        .unwrap();
        for order in [Original, Random, Shuffled] {
            let mut director =
                scalar_director(vec![Some(0), Some(1), Some(0), Some(1)], vec![0, 1]);
            let solution = director.working_solution();
            let context = super::MoveStreamContext::new(4, 17, None).with_selection_order(order);
            let mut cursor = leaf.view().open_cursor_with_context(&director, context);
            cursor
                .state
                .prepare(solution, &mut Scan::new(&mut ()))
                .unwrap();
            let RuntimeScalarCursorState::PillarChange(change) = &cursor.state else {
                unreachable!()
            };
            let original = [0, 1].map(|i| change.inputs.get(i).1.as_ptr());
            let mut writer = super::SnapshotWriter::empty();
            let moves = [0, 1].map(|_| {
                cursor
                    .pull_draw(solution, &mut (), &mut writer)
                    .unwrap()
                    .1
                    .unwrap()
            });
            assert!(cursor.pull_draw(solution, &mut (), &mut writer).is_none());
            drop(cursor);
            for (i, mov) in moves.into_iter().enumerate() {
                assert_eq!(mov.entity_indices(), &[i, i + 2]);
                assert_eq!(mov.entity_indices().as_ptr(), original[i]);
                let signature = mov.tabu_signature(&director).into_owned();
                let undo = mov.do_move(&mut director);
                for &row in mov.entity_indices() {
                    assert_eq!(
                        mov.slot().current_value(director.working_solution(), row),
                        Some(1 - i)
                    );
                }
                mov.undo_move(&mut director, undo);
                assert_eq!(*mov.tabu_signature(&director), signature);
                assert!(mov.is_doable(&director));
                assert_eq!(mov.entity_indices().as_ptr(), original[i]);
            }
        }
    }
}

#[test]
fn pillar_change_all_destinations_borrow_the_original_group() {
    let mut director = scalar_director(vec![Some(0), Some(1), Some(0), Some(1)], vec![0, 1, 2]);
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarChange {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
            value_candidate_limit: None,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    assert_eq!(leaf.view().size(&director), 4);
    let mut store = SnapshotStore::default();
    let mut snapshots = store.writer();
    let mut cursor = leaf.view().open_cursor(&director);
    let solution = director.working_solution();
    cursor
        .state
        .prepare(solution, &mut Scan::new(&mut ()))
        .unwrap();
    let RuntimeScalarCursorState::PillarChange(change) = &cursor.state else {
        unreachable!()
    };
    let original = change.inputs.get(0).1.as_ptr();
    let second = change.inputs.get(1).1.as_ptr();
    let first = cursor
        .pull_draw(solution, &mut (), &mut snapshots)
        .unwrap()
        .1
        .unwrap();
    assert_eq!(first.entity_indices().as_ptr(), original);
    let winner = cursor
        .pull_draw(solution, &mut (), &mut snapshots)
        .unwrap()
        .1
        .unwrap();
    assert_eq!(first.entity_indices(), &[0, 2]);
    assert_eq!(winner.entity_indices().as_ptr(), original);
    for _ in 0..2 {
        let next = cursor
            .pull_draw(solution, &mut (), &mut snapshots)
            .unwrap()
            .1
            .unwrap();
        assert_eq!(next.entity_indices(), &[1, 3]);
        assert_eq!(next.entity_indices().as_ptr(), second);
    }
    assert!(cursor
        .pull_draw(solution, &mut (), &mut snapshots)
        .is_none());
    drop(cursor);
    let undo = first.do_move(&mut director);
    first.undo_move(&mut director, undo);
    assert!(first.is_doable(&director));
    assert!(winner.is_doable(&director));
    winner.do_move(&mut director);
    assert!(!winner.is_doable(&director));
    assert_eq!(winner.entity_indices().as_ptr(), original);
}

#[test]
fn streamed_pairs_preserve_seeded_grid_order_and_replacement() {
    use solverforge_config::SelectionOrder::{Original, Random, Shuffled};
    for n in 0..=32 {
        for order in [Original, Random, Shuffled] {
            let context = super::MoveStreamContext::new(4, 17, None).with_selection_order(order);
            let mut expected = (0..n)
                .flat_map(|i| (i + 1..n).map(move |j| (i, j)))
                .collect::<Vec<_>>();
            context.apply_selection_order(&mut expected, 41);
            let count = expected.len();
            for (draw, pair) in expected.into_iter().enumerate() {
                let rank = context.selection_index(draw, count, 41);
                assert_eq!(super::pillar_pair(n, count - 1 - rank), pair);
            }
        }
    }
}

#[test]
fn pillar_swap_sizing_matches_compatible_pair_order() {
    let director = scalar_director(
        vec![Some(0), Some(1), Some(2), Some(0), Some(1), Some(2)],
        vec![0, 1, 2],
    );
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarSwap {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    let expected = [(0, 1), (0, 2), (1, 2)];
    assert_eq!(leaf.view().size(&director), expected.len());
    let mut store = SnapshotStore::default();
    let mut snapshots = store.writer();
    let mut cursor = leaf.view().open_cursor(&director);
    let solution = director.working_solution();
    cursor
        .state
        .prepare(solution, &mut Scan::new(&mut ()))
        .unwrap();
    let RuntimeScalarCursorState::PillarSwap(swap) = &cursor.state else {
        unreachable!()
    };
    let original = [0, 1, 2].map(|i| swap.groups.get(i).1.as_ptr());
    let moves = expected.map(|_| {
        cursor
            .pull_draw(solution, &mut (), &mut snapshots)
            .unwrap()
            .1
            .unwrap()
    });
    assert!(cursor
        .pull_draw(solution, &mut (), &mut snapshots)
        .is_none());
    drop(cursor);
    for (mov, (i, j)) in moves.into_iter().zip(expected) {
        assert!(mov.is_doable(&director));
        let (left, right) = mov.entity_slices();
        assert_eq!(left, &[i, i + 3]);
        assert_eq!(right, &[j, j + 3]);
        assert_eq!(left.as_ptr(), original[i]);
        assert_eq!(right.as_ptr(), original[j]);
    }
}

#[test]
fn sole_swap_transfers_both_buffers_without_step_storage() {
    let director = scalar_director(vec![Some(0), Some(1), Some(0), Some(1)], vec![0, 1]);
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarSwap {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    let mut cursor = leaf.view().open_cursor(&director);
    let solution = director.working_solution();
    cursor
        .state
        .prepare(solution, &mut Scan::new(&mut ()))
        .unwrap();
    let RuntimeScalarCursorState::PillarSwap(swap) = &cursor.state else {
        unreachable!()
    };
    let original = [0, 1].map(|i| swap.groups.get(i).1.as_ptr());
    // Any attempt to freeze this opening would fail with an unbound writer.
    let mut writer = super::SnapshotWriter::empty();
    let mov = cursor
        .pull_draw(solution, &mut (), &mut writer)
        .unwrap()
        .1
        .unwrap();
    assert!(cursor.pull_draw(solution, &mut (), &mut writer).is_none());
    drop(cursor);
    let (left, right) = mov.entity_slices();
    assert_eq!([left.as_ptr(), right.as_ptr()], original);
}

#[test]
fn capped_windows_borrow_original_rows_for_every_seeded_destination() {
    use solverforge_config::SelectionOrder::{Original, Random, Shuffled};
    let director = scalar_director(vec![Some(0); 4], vec![0, 1, 2]);
    let solution = director.working_solution();
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarChange {
            minimum_sub_pillar_size: 2,
            maximum_sub_pillar_size: 3,
            value_candidate_limit: None,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    let windows: [&[usize]; 5] = [&[0, 1], &[1, 2], &[2, 3], &[0, 1, 2], &[1, 2, 3]];
    assert_eq!(leaf.view().size(&director), 2 * windows.len());
    for order in [Original, Random, Shuffled] {
        let context = super::MoveStreamContext::new(4, 17, None).with_selection_order(order);
        let mut store = SnapshotStore::default();
        let mut snapshots = store.writer();
        let mut cursor = leaf.view().open_cursor_with_context(&director, context);
        cursor
            .state
            .prepare(solution, &mut Scan::new(&mut ()))
            .unwrap();
        let RuntimeScalarCursorState::PillarChange(change) = &cursor.state else {
            unreachable!()
        };
        let originals: [_; 5] = std::array::from_fn(|rank| change.inputs.get(rank).1.as_ptr());
        let identity = change.identity;
        for (rank, rows) in windows.iter().enumerate() {
            let mut values = vec![1, 2];
            context.apply_selection_order(
                &mut values,
                0x5CA1_A2C0_711A_0002
                    ^ identity
                    ^ (rank as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            );
            for expected in values {
                let mov = cursor
                    .pull_draw(solution, &mut (), &mut snapshots)
                    .unwrap()
                    .1
                    .unwrap();
                assert_eq!(mov.entity_indices(), *rows);
                assert_eq!(mov.entity_indices().as_ptr(), originals[rank]);
                let super::RuntimeScalarRecipe::PillarChange { to_value, .. } = mov.into_recipe()
                else {
                    unreachable!()
                };
                assert_eq!(to_value, expected);
            }
        }
        assert!(cursor
            .pull_draw(solution, &mut (), &mut snapshots)
            .is_none());
    }
}

#[test]
fn shared_windows_survive_cursor_close_and_a_second_opening() {
    let director = scalar_director(vec![Some(0); 4], vec![0, 1, 2]);
    let solution = director.working_solution();
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarChange {
            minimum_sub_pillar_size: 2,
            maximum_sub_pillar_size: 4,
            value_candidate_limit: None,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    let mut store = SnapshotStore::<super::PillarRows<usize>>::default();
    let mut snapshots = store.writer();
    let retained = [0, 3].map(|rank| {
        let mut cursor = leaf.view().open_cursor(&director);
        cursor
            .state
            .prepare(solution, &mut Scan::new(&mut ()))
            .unwrap();
        let RuntimeScalarCursorState::PillarChange(change) = &cursor.state else {
            unreachable!()
        };
        let original = change.inputs.get(rank).1.as_ptr();
        for _ in 0..2 * rank {
            let _ = cursor.pull_draw(solution, &mut (), &mut snapshots).unwrap();
        }
        let mov = cursor
            .pull_draw(solution, &mut (), &mut snapshots)
            .unwrap()
            .1
            .unwrap();
        (mov, original)
    });
    for ((mov, original), width) in retained.into_iter().zip([2, 3]) {
        assert_eq!(mov.entity_indices(), &[0, 1, 2][..width]);
        assert_eq!(mov.entity_indices().as_ptr(), original);
        assert!(mov.is_doable(&director));
    }
}

#[test]
fn swap_windows_retain_the_resolved_opening_after_cursor_close() {
    let director = scalar_director([0, 1, 0, 1, 0, 1].map(Some).into(), vec![0, 1]);
    let solution = director.working_solution();
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::PillarSwap {
            minimum_sub_pillar_size: 2,
            maximum_sub_pillar_size: 3,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        None,
    )
    .unwrap();
    let mut store = SnapshotStore::default();
    let mut snapshots = store.writer();
    let mut cursor = leaf.view().open_cursor(&director);
    cursor
        .state
        .prepare(solution, &mut Scan::new(&mut ()))
        .unwrap();
    let RuntimeScalarCursorState::PillarSwap(swap) = &cursor.state else {
        unreachable!()
    };
    let original = [0, 1, 2, 3, 4, 5].map(|rank| swap.groups.get(rank).1.as_ptr());
    let mut moves = Vec::new();
    while let Some((_, Some(mov))) = cursor.pull_draw(solution, &mut (), &mut snapshots) {
        moves.push(mov);
    }
    drop(cursor);
    let mut moves = moves.into_iter();
    for i in 0..6 {
        for j in i + 1..6 {
            let mov = moves.next().unwrap();
            let (left, right) = mov.entity_slices();
            assert_eq!([left.as_ptr(), right.as_ptr()], [original[i], original[j]]);
            assert_eq!(
                [left.len(), right.len()],
                [i, j].map(|rank| [2, 2, 3][rank % 3])
            );
        }
    }
    assert!(moves.next().is_none());
}

#[test]
fn swap_window_preserves_large_offsets_and_widths() {
    use crate::heuristic::selector::pillar_support::SwapWindow;
    let boundary = 1usize << (usize::BITS / 2);
    let minimum = boundary + 11;
    for (start, width) in [(boundary + 7, minimum), (7, minimum + 19)] {
        let window = SwapWindow::new(0, start..start + width, minimum);
        assert_eq!(window.range(minimum), start..start + width);
    }
}

#[test]
fn indexed_pillar_draws_resolve_original_rows_across_pool_exchanges() {
    use super::{MoveStreamContext, PillarChangeCursor, PillarSwapCursor, RuntimeScalarRecipe};
    let director = scalar_director([0, 1, 2, 0, 1, 2, 0, 1, 2].map(Some).into(), vec![0, 1, 2]);
    let solution = director.working_solution();
    let dynamic = slot();
    let slot = super::ScalarSlotRef::Dynamic(&dynamic);
    let mut work = ();
    let mut scan = Scan::new(&mut work);
    let mut writer = super::SnapshotWriter::empty();
    let mut pool = None;
    for (min, max, n) in [(0, 0, 3), (2, 3, 9)] {
        let context = MoveStreamContext::default();
        let mut change =
            PillarChangeCursor::new(slot, solution, context, min, max, None, &mut scan).unwrap();
        let mut swap = PillarSwapCursor::new(slot, solution, context, min, max, &mut scan).unwrap();
        let origin = |rows: &[usize]| (rows.as_ptr(), rows.len());
        let changes: [_; 9] = std::array::from_fn(|i| origin(change.inputs.get(i % n).1));
        let swaps: [_; 9] = std::array::from_fn(|i| origin(swap.groups.get(i % n).1));
        let mut retained_change = None;
        let mut retained_swap = None;
        let mut change_id = None;
        let mut swap_id = None;
        for i in 0..n {
            writer.exchange(&mut pool, Some(min));
            for _ in 0..2 {
                let Some(RuntimeScalarRecipe::PillarChange { entity_indices, .. }) =
                    change.next_recipe(solution, &mut scan, &mut writer)
                else {
                    panic!("expected change")
                };
                let id = entity_indices.opening_id().unwrap();
                assert_eq!(*change_id.get_or_insert(id), id);
                let resolved = entity_indices.resolve(writer.get(id));
                assert_eq!(resolved.opening_id(), None);
                assert_eq!(origin(&resolved), changes[i]);
                if i == 1 {
                    retained_change = Some(entity_indices);
                }
            }
            writer.exchange(&mut pool, None);
            writer.exchange(&mut pool, Some(min + 1));
            for &right_origin in &swaps[i + 1..n] {
                let Some(RuntimeScalarRecipe::PillarSwap { rows, .. }) =
                    swap.next_recipe(solution, &mut scan, &mut writer)
                else {
                    panic!("expected swap")
                };
                let id = rows.opening_id().unwrap();
                assert_eq!(*swap_id.get_or_insert(id), id);
                assert_ne!(change_id, swap_id);
                let resolved = rows.resolve(writer.get(id));
                assert_eq!(resolved.opening_id(), None);
                let (left, right) = resolved.slices();
                assert_eq!((origin(left), origin(right)), (swaps[i], right_origin));
                if i == 1 {
                    retained_swap = Some(rows);
                }
            }
            writer.exchange(&mut pool, None);
        }
        let arena = pool.as_mut().unwrap();
        let change = retained_change
            .unwrap()
            .into_owned(arena.take(change_id.unwrap()));
        assert_eq!(origin(&change), changes[1]);
        let swap = retained_swap
            .unwrap()
            .into_owned(arena.take(swap_id.unwrap()));
        let (left, right) = swap.slices();
        assert_eq!((origin(left), origin(right)), (swaps[1], swaps[n - 1]));
    }
}
