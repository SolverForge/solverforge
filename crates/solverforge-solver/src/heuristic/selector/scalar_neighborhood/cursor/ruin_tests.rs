//! Ruin batch generation against the full-reset reference algorithm.

use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};

use crate::builder::RuntimeScalarSlot;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::scalar_neighborhood::{
    spec::{RuntimeScalarRecipe, ScalarNeighborhoodSpec},
    tests::{scalar_director, slot, Plan},
    ScalarNeighborhoodLeaf,
};
use crate::heuristic::selector::snapshots::SnapshotWriter;
use crate::stats::choice::{Cost, Observe};
use solverforge_config::{RecreateHeuristicType, SelectionOrder};

/// The reference: resets the whole permutation to the identity before every
/// batch.
fn full_reset_batches(
    entity_count: usize,
    min_ruin_count: usize,
    max_ruin_count: usize,
    moves_per_step: usize,
    rng: &mut SmallRng,
) -> Vec<Vec<usize>> {
    let min = min_ruin_count.min(entity_count);
    let max = max_ruin_count.min(entity_count);
    let mut permutation: Vec<usize> = (0..entity_count).collect();
    (0..moves_per_step)
        .map(|_| {
            if entity_count == 0 {
                return Vec::new();
            }
            for (index, entity) in permutation.iter_mut().enumerate() {
                *entity = index;
            }
            let ruin_count = if min == max {
                min
            } else {
                rng.random_range(min..=max)
            };
            for index in 0..ruin_count {
                let swap_index = rng.random_range(index..entity_count);
                permutation.swap(index, swap_index);
            }
            permutation[..ruin_count].to_vec()
        })
        .collect()
}

#[test]
fn ruin_batches_match_the_full_reset_reference() {
    for entity_count in 0..40 {
        for (min, max) in [(0, 0), (1, 1), (1, 3), (2, 8), (5, 5), (0, 40), (39, 60)] {
            for seed in 0..25u64 {
                let leaf = leaf(min, max, 7);
                let mut stream = super::ScalarRuinStreamState {
                    stream: Some(Box::new(super::Stream::new(SmallRng::seed_from_u64(seed)))),
                };
                let mut reference = SmallRng::seed_from_u64(seed);
                let mut cursor = super::RuinRecreateCursor::new(
                    &leaf.view(),
                    &mut stream,
                    entity_count,
                    MoveStreamContext::default(),
                );
                let expected = full_reset_batches(entity_count, min, max, 7, &mut reference);
                if entity_count == 0 {
                    assert!(cursor.prepare(&mut ()).is_none());
                    assert!(cursor.batches.is_empty());
                    continue;
                }
                cursor.prepare(&mut ()).unwrap();
                assert_eq!(
                    cursor.batches, expected,
                    "entity_count {entity_count}, ruin {min}..={max}, seed {seed}"
                );
                cursor.reclaim(&mut stream);
                assert_eq!(
                    stream.stream.as_mut().unwrap().draws.rng.random::<u64>(),
                    reference.random::<u64>()
                );
            }
        }
    }
}

fn leaf(min: usize, max: usize, batches: usize) -> ScalarNeighborhoodLeaf<RuntimeScalarSlot<Plan>> {
    ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::RuinRecreate {
            min_ruin_count: min,
            max_ruin_count: max,
            moves_per_step: batches,
            value_candidate_limit: None,
            recreate_heuristic_type: RecreateHeuristicType::FirstFit,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        Some(17),
    )
    .unwrap()
}

#[derive(Default)]
struct Control {
    cost: Cost,
    stop: Option<u128>,
    stop_probe: Option<u128>,
}
impl Observe for Control {
    fn stopped(&mut self) -> bool {
        self.stop == Some(self.cost.index_rows) || self.stop_probe == Some(self.cost.probes)
    }
    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.cost)
    }
}

#[test]
fn ruin_resumes_across_the_in_place_limit_without_redrawing() {
    for size in [super::IN_PLACE_LIMIT, super::IN_PLACE_LIMIT + 1] {
        let leaf = leaf(size, size, 3);
        let mut stream = super::ScalarRuinStreamState {
            stream: Some(Box::new(super::Stream::new(SmallRng::seed_from_u64(42)))),
        };
        let mut cursor = super::RuinRecreateCursor::new(
            &leaf.view(),
            &mut stream,
            size,
            MoveStreamContext::default(),
        );
        let mut control = Control::default();
        for stop in 1..(size * 3) as u128 {
            control.stop = Some(stop);
            assert!(cursor.prepare(&mut control).is_none());
            assert_eq!(control.cost.index_rows, stop);
        }
        control.stop = None;
        cursor.prepare(&mut control).unwrap();
        assert_eq!(control.cost.index_rows, (size * 3) as u128);
        assert_eq!(control.cost.probes, 0);
        let mut reference = SmallRng::seed_from_u64(42);
        assert_eq!(
            cursor.batches,
            full_reset_batches(size, size, size, 3, &mut reference)
        );
        if size <= super::IN_PLACE_LIMIT {
            assert_eq!(cursor.opening.as_ref().unwrap().displaced.capacity(), 0);
        }
    }
}

#[test]
fn rejected_ruin_opening_charges_draws_once_without_a_policy() {
    let director = scalar_director(vec![Some(1); 5], vec![]);
    let leaf = leaf(2, 2, 7);
    let mut state = leaf.view().new_stream_state();
    let mut cursor = leaf.view().open_cursor_with_stream_state(
        &mut state,
        &director,
        MoveStreamContext::default(),
    );
    let mut control = Control {
        stop: Some(5),
        ..Default::default()
    };
    assert!(cursor
        .pull_move(director.working_solution(), &mut control)
        .is_none());
    assert_eq!(control.cost.index_rows, 5);
    assert_eq!(control.cost.probes, 0);
    control.stop = None;
    assert!(cursor
        .pull_move(director.working_solution(), &mut control)
        .is_none());
    assert_eq!(control.cost.index_rows, 14);
    assert_eq!(control.cost.probes, 10 + 7 * 4);
    let drained = control.cost;
    assert!(cursor
        .pull_move(director.working_solution(), &mut control)
        .is_none());
    assert_eq!(control.cost, drained);
}

#[test]
fn ruin_opening_retries_and_reopens_in_seed_order() {
    let director = scalar_director(vec![Some(1); 6], vec![1]);
    let leaf = leaf(1, 5, 9);
    for order in [
        SelectionOrder::Original,
        SelectionOrder::Shuffled,
        SelectionOrder::Random,
    ] {
        let context = MoveStreamContext::new(4, 321, None).with_selection_order(order);
        let mut state = leaf.view().new_stream_state();
        let mut rng = SmallRng::seed_from_u64(42);
        let super::super::ScalarNeighborhoodStreamState::Ruin(stream) = &mut state else {
            unreachable!()
        };
        stream.stream.as_mut().unwrap().draws.rng = SmallRng::seed_from_u64(42);
        let address = std::ptr::from_ref(stream.stream.as_deref().unwrap());
        for step in 0..5 {
            let batches = full_reset_batches(6, 1, 5, 9, &mut rng);
            let expected = (0..batches.len()).map(|offset| {
                &batches[context.selection_index(offset, batches.len(), 0x5CA1_A2C0_7A11_0001)]
            });
            let mut cursor = leaf
                .view()
                .open_cursor_with_stream_state(&mut state, &director, context);
            if step == 0 {
                cursor.reclaim_stream(&mut state);
                continue;
            }
            let mut control = Control {
                stop: Some(3),
                ..Default::default()
            };
            assert!(cursor
                .pull_move(director.working_solution(), &mut control)
                .is_none());
            assert_eq!(control.cost.index_rows, 3);
            if step == 1 {
                cursor.reclaim_stream(&mut state);
                continue;
            }
            control.stop = None;
            use crate::heuristic::r#move::Move;
            let mut snapshots = SnapshotWriter::empty();
            let mut sources = Vec::new();
            for rows in expected {
                let (draw, mov) = cursor
                    .pull_draw(director.working_solution(), &mut control, &mut snapshots)
                    .unwrap();
                if let Some(mov) = mov {
                    let id = super::CandidateId::new(sources.len());
                    if let Some(draw) = draw {
                        cursor.bind_draw(draw, id);
                    }
                    sources.push(mov);
                }
                let index = draw.map_or_else(
                    || sources.len() - 1,
                    |id| cursor.draw_source(id).unwrap().index(),
                );
                assert_eq!(sources[index].entity_indices(), rows);
            }
            assert!(cursor
                .pull_draw(director.working_solution(), &mut control, &mut snapshots)
                .is_none());
            cursor.reclaim_stream(&mut state);
            let super::super::ScalarNeighborhoodStreamState::Ruin(stream) = &state else {
                unreachable!()
            };
            assert_eq!(
                address,
                std::ptr::from_ref(stream.stream.as_deref().unwrap())
            );
        }
    }
}

#[test]
fn random_ruin_moves_the_first_permutation_once_and_retires_its_aliases() {
    use crate::heuristic::r#move::Move;
    use crate::heuristic::selector::move_selector::{CandidateId, MoveCursor};
    let director = scalar_director(vec![Some(1); 17], vec![1]);
    let leaf = leaf(17, 17, 32);
    let mut state = leaf.view().new_stream_state();
    let context = MoveStreamContext::new(4, 321, None).with_selection_order(SelectionOrder::Random);
    let mut cursor = leaf
        .view()
        .open_cursor_with_stream_state(&mut state, &director, context);
    let super::super::RuntimeScalarCursorState::RuinRecreate(ruin) = &mut cursor.state else {
        unreachable!()
    };
    ruin.prepare(&mut ()).unwrap();
    let source = ruin
        .schedule
        .iter()
        .position(|draw| draw.remaining > 1)
        .unwrap();
    let expected = ruin.batches[source].as_ptr();
    let mut offsets = ruin
        .schedule
        .iter()
        .enumerate()
        .filter_map(|(i, draw)| (draw.source == Some(source)).then_some(CandidateId::new(i)));
    let first = offsets.next().unwrap();
    let second = offsets.next().unwrap();
    for _ in 0..=first.index() {
        cursor.next_candidate(director.working_solution()).unwrap();
    }
    assert_eq!(
        cursor.candidate(first).unwrap().entity_indices().as_ptr(),
        expected
    );
    assert!(cursor.candidate(second).is_none());
    assert!(!cursor.release_candidate(second));
    for _ in first.index()..second.index() {
        cursor.next_candidate(director.working_solution()).unwrap();
    }
    assert_eq!(
        cursor.candidate(second).unwrap().entity_indices().as_ptr(),
        expected
    );
    let winner = cursor.take_candidate(second);
    assert_eq!(winner.entity_indices().as_ptr(), expected);
    assert!(cursor.candidate(first).is_none());
    assert!(!cursor.release_candidate(first));
}

#[test]
fn wide_domains_charge_only_one_witness_per_row_and_keep_exact_batches() {
    use crate::builder::{ScalarVariableSlot, ValueSource};

    const N: usize = 4096;
    let director = scalar_director((0..N).map(Some).collect(), vec![]);
    let mut leaf = leaf(4, 8, N);
    leaf.slot = RuntimeScalarSlot::Static(ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |_| N,
        "value",
        |_, row, _| Some(row),
        |_, _, _, _| unreachable!(),
        ValueSource::CountableRange { from: 0, to: N },
        false,
    ));
    let mut state = leaf.view().new_stream_state();
    let mut cursor = leaf.view().open_cursor_with_stream_state(
        &mut state,
        &director,
        MoveStreamContext::default(),
    );
    let mut control = Control::default();
    let mut draws = 0u128;
    for _ in 0..N {
        let mov = cursor
            .pull_move(director.working_solution(), &mut control)
            .unwrap();
        let RuntimeScalarRecipe::RuinRecreate {
            entity_indices,
            value_candidate_limit,
            ..
        } = mov.into_recipe()
        else {
            unreachable!()
        };
        assert_eq!(value_candidate_limit, None);
        assert!((4..=8).contains(&entity_indices.len()));
        assert_eq!(entity_indices.capacity(), entity_indices.len());
        draws += entity_indices.len() as u128;
    }
    assert!(cursor
        .pull_move(director.working_solution(), &mut control)
        .is_none());
    assert_eq!(control.cost.index_rows, draws);
    // Assignment, lookup and witness per row; size, batch and first assigned
    // per batch; assignment and recreation checks per drawn entity.
    assert_eq!(control.cost.probes, 6 * N as u128 + 2 * draws);
}

#[test]
fn zero_source_limit_does_not_admit_a_witness() {
    let director = scalar_director(vec![Some(1)], vec![1, 2]);
    let mut leaf = leaf(1, 1, 1);
    let ScalarNeighborhoodSpec::RuinRecreate {
        value_candidate_limit,
        ..
    } = &mut leaf.spec
    else {
        unreachable!()
    };
    *value_candidate_limit = Some(0);
    let mut state = leaf.view().new_stream_state();
    let mut cursor = leaf.view().open_cursor_with_stream_state(
        &mut state,
        &director,
        MoveStreamContext::default(),
    );
    let mut control = Control::default();
    assert!(cursor
        .pull_move(director.working_solution(), &mut control)
        .is_none());
    assert_eq!(control.cost.probes, 6);
}

#[test]
fn ruin_snapshot_retries_without_promoting_unassigned_rows_with_witnesses() {
    const N: usize = 4096;
    let director = scalar_director(vec![None; N], vec![1]);
    let leaf = leaf(1, 1, N);
    let mut state = leaf.view().new_stream_state();
    let super::super::ScalarNeighborhoodStreamState::Ruin(stream) = &mut state else {
        unreachable!()
    };
    let mut cursor =
        super::RuinRecreateCursor::new(&leaf.view(), stream, N, MoveStreamContext::default());
    let mut control = Control::default();
    cursor.prepare(&mut control).unwrap();
    let interrupted = N as u128 + 3;
    control.stop_probe = Some(interrupted);
    assert!(cursor
        .next_recipe(
            director.working_solution(),
            &mut super::Scan::new(&mut control)
        )
        .is_none());
    assert_eq!(control.cost.probes, interrupted);
    assert!(cursor.snapshot.is_none());
    assert_eq!(cursor.offset, 0);

    control.stop_probe = None;
    assert!(cursor
        .next_recipe(
            director.working_solution(),
            &mut super::Scan::new(&mut control)
        )
        .is_none());
    assert_eq!(cursor.offset, N);
    assert_eq!(control.cost.probes, interrupted + 6 * N as u128);
    let rows = cursor.snapshot.as_ref().unwrap();
    assert_eq!(rows.capacity() * size_of::<super::Eligibility>(), N);
}
