use super::*;
use crate::heuristic::selector::scalar_neighborhood::spec::ScalarNeighborhoodSpec;

#[test]
fn scalar_change_coverage_across_all_selection_orders_matches_drained_size() {
    use super::super::ScalarNeighborhoodLeaf;
    use crate::builder::RuntimeScalarSlot;
    use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
    use solverforge_config::SelectionOrder;

    let order_modes = [
        SelectionOrder::Original,
        SelectionOrder::Random,
        SelectionOrder::Shuffled,
        SelectionOrder::Sorted,
        SelectionOrder::Probabilistic,
    ];
    for (mode_index, mode) in order_modes.iter().enumerate() {
        let director = director(Plan {
            values: vec![Some(0), None, Some(1), Some(1)],
            candidates: vec![0, 1, 2],
            score: None,
        });
        let leaf = ScalarNeighborhoodLeaf::from_spec(
            ScalarNeighborhoodSpec::Change {
                value_candidate_limit: None,
            },
            RuntimeScalarSlot::Dynamic(slot()),
            Some(0x50 + mode_index as u64),
        )
        .expect("test slot supplies the change capability");
        let expected_size = leaf.view().size(&director);
        let mut state = leaf.view().new_stream_state();
        let mut cursor = leaf.view().open_cursor_with_stream_state(
            &mut state,
            &director,
            MoveStreamContext::default().with_selection_order(*mode),
        );
        let mut drained = 0usize;
        while cursor
            .next_owned_candidate(director.working_solution())
            .is_some()
        {
            drained += 1;
        }
        assert_eq!(
            drained, expected_size,
            "order {mode:?}: the drained stream must match the finite size() count without a \
             second eager collector",
        );
    }
}

#[test]
fn in_place_usize_order_gather_matches_canonical_rotation() {
    use crate::heuristic::selector::move_selector::MoveStreamContext;
    use solverforge_config::SelectionOrder;

    let contexts = [
        MoveStreamContext::default().with_selection_order(SelectionOrder::Random),
        MoveStreamContext::default().with_selection_order(SelectionOrder::Shuffled),
    ];
    for (index, context) in contexts.iter().enumerate() {
        for len in [2usize, 3, 8, 17, 64] {
            let canonical: Vec<usize> = (0..len)
                .map(|offset| 100 + offset * 7 % (len + 3))
                .collect();
            let salt = 0xAB ^ len as u64;
            let expected: Vec<_> = (0..len)
                .map(|offset| canonical[context.selection_index(offset, len, salt)])
                .collect();
            let mut actual = canonical;
            context.apply_selection_order(&mut actual, salt);
            assert_eq!(
                actual, expected,
                "in-place gather must equal the canonical rotation (order {index}, len {len})"
            );
            for salt in 0..32 {
                struct Payload(usize);
                let payloads: Vec<_> = (0..len).map(Payload).collect();
                let mut draws: Vec<_> = payloads.iter().collect();
                context.apply_selection_order(&mut draws, salt);
                for (offset, draw) in draws.into_iter().enumerate() {
                    let src = context.selection_index(offset, len, salt);
                    assert_eq!(draw.0, src);
                    assert!(std::ptr::eq(draw, &payloads[src]));
                }
            }
        }
    }
}

#[test]
fn non_stopping_discovery_keeps_probe_charges_without_polling() {
    use super::super::ScalarNeighborhoodLeaf;
    use crate::builder::RuntimeScalarSlot;
    use crate::stats::choice::{ControlOnly, Cost, Observe};

    struct Meter(Cost);
    impl Observe for Meter {
        const CAN_STOP: bool = false;

        fn stopped(&mut self) -> bool {
            panic!("a non-stopping scan must not poll")
        }
        fn meter(&mut self) -> Option<&mut Cost> {
            Some(&mut self.0)
        }
    }

    let director = scalar_director(vec![Some(0), Some(1)], vec![0, 1]);
    let leaf = ScalarNeighborhoodLeaf::from_spec(
        ScalarNeighborhoodSpec::Change {
            value_candidate_limit: None,
        },
        RuntimeScalarSlot::Dynamic(slot()),
        Some(17),
    )
    .unwrap();
    let mut cursor = leaf.view().open_cursor(&director);
    let mut meter = Meter(Cost::default());
    for probes in [4, 4, 8, 8] {
        assert!(cursor
            .pull_move(director.working_solution(), &mut ControlOnly(&mut meter))
            .is_some());
        assert_eq!(meter.0.probes, probes);
    }
    assert!(cursor
        .pull_move(director.working_solution(), &mut meter)
        .is_none());
    assert_eq!(meter.0.probes, 8);
}

#[test]
fn canonical_rows_resume_after_partial_domain_or_diagonal_scan() {
    use super::super::{spec::RuntimeScalarRecipe, ScalarNeighborhoodLeaf};
    use crate::builder::RuntimeScalarSlot;
    use crate::stats::choice::{Cost, Observe};

    struct Cut(Cost, Option<u128>);
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.1 == Some(self.0.probes)
        }
        fn meter(&mut self) -> Option<&mut Cost> {
            Some(&mut self.0)
        }
    }

    let director = scalar_director(vec![Some(0), Some(1), Some(2)], vec![0, 1, 2]);
    // Interrupt the second domain after one value, then the second swap
    // row after the first rejected orientation. Only the domain restarts.
    for (spec, stop, total, expected) in [
        (
            ScalarNeighborhoodSpec::Change {
                value_candidate_limit: None,
            },
            7,
            3 * (1 + 3 + 1) + 2,
            (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).collect(),
        ),
        (
            ScalarNeighborhoodSpec::Swap,
            12,
            3 * 3 + 3 * 4,
            vec![(0, 1), (0, 2), (1, 2)],
        ),
    ] {
        let leaf =
            ScalarNeighborhoodLeaf::from_spec(spec, RuntimeScalarSlot::Dynamic(slot()), Some(17))
                .unwrap();
        let mut cursor = leaf.view().open_cursor(&director);
        let mut work = Cut(Cost::default(), Some(stop));
        let mut actual = Vec::new();
        loop {
            if let Some(mov) = cursor.pull_move(director.working_solution(), &mut work) {
                actual.push(match mov.into_recipe() {
                    RuntimeScalarRecipe::Change {
                        entity_index,
                        to_value: Some(value),
                        ..
                    } => (entity_index, value),
                    RuntimeScalarRecipe::Swap {
                        entity_indices: [left_entity_index, right_entity_index],
                        ..
                    } => (left_entity_index, right_entity_index),
                    _ => panic!("unexpected scalar move"),
                });
            } else if let Some(stop) = work.1.take() {
                assert_eq!(work.0.probes, stop);
            } else {
                break;
            }
        }
        assert_eq!(actual, expected);
        assert_eq!(work.0.probes, total);
    }
}
