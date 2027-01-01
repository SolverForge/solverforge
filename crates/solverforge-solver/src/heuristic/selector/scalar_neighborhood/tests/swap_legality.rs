//! Native scalar swap legality against every value source, without
//! materializing the value range at cursor open.

use std::cell::Cell;

use super::*;
use crate::builder::{RuntimeScalarSlot, ScalarVariableSlot, ValueSource};
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
use crate::heuristic::selector::pillar_support::{ChangeRows, PillarRows, SwapRows};
use crate::heuristic::selector::scalar_neighborhood::spec::{
    RuntimeScalarRecipe, ScalarNeighborhoodSpec,
};
use crate::heuristic::selector::scalar_neighborhood::ScalarNeighborhoodLeaf;

thread_local! {
    static COUNT_CALLS: Cell<usize> = const { Cell::new(0) };
}

fn row_count(plan: &Plan) -> usize {
    plan.values.len()
}

fn row_get(plan: &Plan, entity_index: usize, _variable_index: usize) -> Option<usize> {
    plan.values[entity_index]
}

fn row_set(plan: &mut Plan, entity_index: usize, _variable_index: usize, value: Option<usize>) {
    plan.values[entity_index] = value;
}

fn candidate_count(plan: &Plan, _provider_index: usize) -> usize {
    COUNT_CALLS.with(|calls| calls.set(calls.get() + 1));
    plan.candidates.len()
}

fn huge_count(_plan: &Plan, _provider_index: usize) -> usize {
    COUNT_CALLS.with(|calls| calls.set(calls.get() + 1));
    1 << 40
}

/// Each entity accepts a different suffix of the candidate list.
fn candidate_suffix(plan: &Plan, entity_index: usize, _variable_index: usize) -> &[usize] {
    &plan.candidates[entity_index.min(plan.candidates.len())..]
}

fn static_slot(
    value_source: ValueSource<Plan>,
    allows_unassigned: bool,
) -> RuntimeScalarSlot<Plan> {
    RuntimeScalarSlot::Static(ScalarVariableSlot::new(
        0,
        0,
        "Row",
        row_count,
        "value",
        row_get,
        row_set,
        value_source,
        allows_unassigned,
    ))
}

fn swap_pairs(slot: RuntimeScalarSlot<Plan>, plan: Plan) -> Vec<(usize, usize)> {
    let director = director(plan);
    let leaf = ScalarNeighborhoodLeaf::from_spec(ScalarNeighborhoodSpec::Swap, slot, Some(23))
        .expect("static slot supplies the swap capability");
    let mut state = leaf.view().new_stream_state();
    let mut cursor = leaf.view().open_cursor_with_stream_state(
        &mut state,
        &director,
        MoveStreamContext::default(),
    );
    let mut pairs = Vec::new();
    while let Some(mov) = cursor.next_owned_candidate(director.working_solution()) {
        match mov.into_recipe() {
            RuntimeScalarRecipe::Swap {
                entity_indices: [left_entity_index, right_entity_index],
                ..
            } => pairs.push((left_entity_index, right_entity_index)),
            _ => panic!("the swap leaf emits only swap recipes"),
        }
    }
    pairs
}

/// The legality rule the eager per-entity snapshot applied: membership in the
/// materialized value list, `None` per the slot, any assigned value for an
/// empty source.
fn legal_by_materialized_values(
    slot: &RuntimeScalarSlot<Plan>,
    plan: &Plan,
    entity_index: usize,
    value: Option<usize>,
) -> bool {
    let RuntimeScalarSlot::Static(slot) = slot else {
        unreachable!("these tests drive native slots");
    };
    if matches!(slot.value_source, ValueSource::Empty) {
        return value.is_some();
    }
    match value {
        Some(value) => slot.values_for_entity(plan, entity_index).contains(&value),
        None => slot.allows_unassigned,
    }
}

fn expected_pairs(slot: &RuntimeScalarSlot<Plan>, plan: &Plan) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for left in 0..plan.values.len() {
        for right in (left + 1)..plan.values.len() {
            let (left_value, right_value) = (plan.values[left], plan.values[right]);
            if left_value != right_value
                && legal_by_materialized_values(slot, plan, left, right_value)
                && legal_by_materialized_values(slot, plan, right, left_value)
            {
                pairs.push((left, right));
            }
        }
    }
    pairs
}

fn plan() -> Plan {
    Plan {
        values: vec![
            Some(0),
            Some(3),
            None,
            Some(1),
            Some(7),
            Some(2),
            Some(1),
            None,
        ],
        candidates: vec![0, 1, 2, 3],
        score: None,
    }
}

#[test]
fn swap_legality_matches_the_materialized_value_rule_for_every_source() {
    let sources = [
        ValueSource::Empty,
        ValueSource::CountableRange { from: 1, to: 4 },
        ValueSource::SolutionCount {
            count_fn: candidate_count,
            provider_index: 0,
        },
        ValueSource::EntitySlice {
            values_for_entity: candidate_suffix,
        },
    ];
    for source in sources {
        for allows_unassigned in [false, true] {
            let slot = static_slot(source, allows_unassigned);
            let expected = expected_pairs(&slot, &plan());
            let mut actual = swap_pairs(slot, plan());
            let emitted = actual.len();
            actual.sort_unstable();
            actual.dedup();
            assert_eq!(actual.len(), emitted, "{source:?}: no pair repeats");
            assert_eq!(
                actual, expected,
                "{source:?}, allows_unassigned={allows_unassigned}"
            );
        }
    }
}

#[test]
fn uniform_swap_keeps_unassigned_distinct_and_retries_the_interrupted_pair() {
    use crate::stats::choice::{Cost, Observe};
    use solverforge_config::SelectionOrder;

    struct Cut(Cost);
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.0.probes == 9
        }
        fn meter(&mut self) -> Option<&mut Cost> {
            Some(&mut self.0)
        }
    }

    let director = director(Plan {
        values: vec![None, Some(0), Some(usize::MAX), Some(1)],
        candidates: Vec::new(),
        score: None,
    });
    let solution = director.working_solution();
    let slot = static_slot(ValueSource::CountableRange { from: 0, to: 2 }, true);
    let leaf = ScalarNeighborhoodLeaf::from_spec(ScalarNeighborhoodSpec::Swap, slot, None).unwrap();
    let context = MoveStreamContext::default().with_selection_order(SelectionOrder::Original);
    let mut cursor = leaf.view().open_cursor_with_context(&director, context);
    // Four snapshot reads, the diagonal, orientation, both values and the
    // right value's legality. Stopping before the left check must not advance.
    let mut cut = Cut(Cost::default());
    assert!(cursor.pull_move(solution, &mut cut).is_none());
    assert_eq!(cut.0.probes, 9);
    for expected in [[0, 1], [0, 3], [1, 3]] {
        let mov = cursor.next_owned_candidate(solution).unwrap();
        let RuntimeScalarRecipe::Swap { entity_indices, .. } = mov.into_recipe() else {
            panic!("expected swap");
        };
        assert_eq!(entity_indices, expected);
    }
    assert!(cursor.next_owned_candidate(solution).is_none());
}

#[test]
fn native_swap_preserves_full_width_values_and_repeated_nulls() {
    for source in [
        ValueSource::Empty,
        ValueSource::EntitySlice {
            values_for_entity: candidate_suffix,
        },
    ] {
        let plan = Plan {
            values: vec![Some(usize::MAX), None, Some(0), Some(usize::MAX), None],
            candidates: vec![0, usize::MAX, 0, usize::MAX, 0],
            score: None,
        };
        let slot = static_slot(source, true);
        let expected = expected_pairs(&slot, &plan);
        let mut actual = swap_pairs(slot, plan);
        actual.sort_unstable();
        assert_eq!(actual, expected);
    }
}

#[test]
fn counted_source_is_read_once_at_cursor_open() {
    COUNT_CALLS.with(|calls| calls.set(0));
    let slot = static_slot(
        ValueSource::SolutionCount {
            count_fn: candidate_count,
            provider_index: 0,
        },
        false,
    );
    let director = director(plan());
    let leaf = ScalarNeighborhoodLeaf::from_spec(ScalarNeighborhoodSpec::Swap, slot, Some(23))
        .expect("static slot supplies the swap capability");
    let mut state = leaf.view().new_stream_state();
    let mut cursor = leaf.view().open_cursor_with_stream_state(
        &mut state,
        &director,
        MoveStreamContext::default(),
    );
    assert_eq!(COUNT_CALLS.with(Cell::get), 1, "the count is read at open");
    while cursor
        .next_owned_candidate(director.working_solution())
        .is_some()
    {}
    assert_eq!(
        COUNT_CALLS.with(Cell::get),
        1,
        "enumeration tests against the count read at open"
    );
}

#[test]
fn opening_never_materializes_the_value_range() {
    // A 2^40-value range cannot be collected per entity; the cursor must
    // bound-check against it instead.
    COUNT_CALLS.with(|calls| calls.set(0));
    let slot = static_slot(
        ValueSource::SolutionCount {
            count_fn: huge_count,
            provider_index: 0,
        },
        false,
    );
    let pairs = swap_pairs(slot, plan());
    assert_eq!(COUNT_CALLS.with(Cell::get), 1);
    assert!(!pairs.is_empty());
}

#[test]
fn native_ranges_preserve_seeded_order_and_charge_retried_reads() {
    use crate::stats::choice::{Cost, Observe};
    use solverforge_config::SelectionOrder;

    struct Cut(Cost, Option<u128>);
    impl Observe for Cut {
        fn stopped(&mut self) -> bool {
            self.1 == Some(self.0.probes)
        }
        fn meter(&mut self) -> Option<&mut Cost> {
            Some(&mut self.0)
        }
    }

    let director = director(plan());
    let solution = director.working_solution();
    let n = solution.values.len();
    for order in [
        SelectionOrder::Original,
        SelectionOrder::Random,
        SelectionOrder::Shuffled,
    ] {
        let context = MoveStreamContext::new(4, 73, None).with_selection_order(order);
        let mut pairs = Vec::new();
        let mut probes = n as u128;
        for left in 0..n {
            for offset in 0..n {
                let right = context.selection_index(
                    offset,
                    n,
                    0x5A09_5CA1_AA00_0002 ^ left as u64 ^ 0xD1B5_4A32_D192_ED03,
                );
                probes += 1;
                if left >= right {
                    continue;
                }
                probes += 2;
                let a = solution.values[left];
                let b = solution.values[right];
                if a == b {
                    continue;
                }
                probes += 1;
                if !matches!(b, Some(0..=3)) {
                    continue;
                }
                probes += 1;
                if matches!(a, Some(0..=3)) {
                    pairs.push((left, right));
                }
            }
        }
        let permutation = context.source_permutation(n, 0xC4A4_6E00_0000_0001);
        let changes = (0..n)
            .flat_map(|i| (10..13).map(move |v| (permutation.index(i), v)))
            .collect();
        for (spec, from, expected, total, stop) in [
            (ScalarNeighborhoodSpec::Swap, 0, pairs, probes, n as u128),
            (
                ScalarNeighborhoodSpec::Change {
                    value_candidate_limit: Some(3),
                },
                10,
                changes,
                n as u128 * 5 + 2,
                2,
            ),
        ] {
            let slot = static_slot(ValueSource::CountableRange { from, to: from + 4 }, false);
            let leaf = ScalarNeighborhoodLeaf::from_spec(spec, slot, Some(23)).unwrap();
            let mut cursor = leaf.view().open_cursor_with_context(&director, context);
            let mut work = Cut(Cost::default(), Some(stop));
            assert!(cursor.pull_move(solution, &mut work).is_none());
            assert_eq!(work.0.probes, stop);
            work.1 = None;
            let mut actual = Vec::new();
            while let Some(mov) = cursor.pull_move(solution, &mut work) {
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
                    _ => panic!("unexpected recipe"),
                });
            }
            assert_eq!(actual, expected, "{order:?}");
            assert_eq!(work.0.probes, total, "{order:?}");
        }
    }
}
#[test]
fn scalar_moves_lend_recipe_coordinates_in_sampled_order() {
    use crate::builder::context::scalar_access::ScalarSlotRef;
    use crate::heuristic::r#move::Move;
    use crate::heuristic::selector::scalar_neighborhood::RuntimeScalarMove;
    assert!(size_of::<RuntimeScalarMove<Plan>>() <= 8 * size_of::<usize>());
    assert_eq!(
        size_of::<RuntimeScalarMove<Plan>>(),
        size_of::<RuntimeScalarRecipe<Plan>>()
    );
    let RuntimeScalarSlot::Static(native) = static_slot(ValueSource::Empty, false) else {
        unreachable!()
    };
    let slot = ScalarSlotRef::Static(&native);
    let left = vec![6];
    let right = vec![3, 5, 2];
    let origins = [left.as_ptr(), right.as_ptr()];
    let opening = PillarRows::pair(left, right);
    let mov = RuntimeScalarMove::from_recipe(RuntimeScalarRecipe::PillarSwap {
        slot,
        rows: SwapRows::full(&opening, [0, 1]),
    });
    assert_eq!(mov.entity_indices().as_ptr(), origins[0]);
    assert_eq!(mov.entity_slices().1.as_ptr(), origins[1]);
    let mut visited = Vec::new();
    mov.for_each_affected_entity(&mut |entity| visited.push(entity.entity_index));
    assert_eq!(visited, [6, 3, 5, 2]);
    assert_eq!(
        mov.candidate_trace_identity(),
        Some(crate::stats::CandidateTraceIdentity::logical_move(
            mov.descriptor_index(),
            mov.variable_name(),
            "scalar_pillar_swap",
            [6, usize::MAX, 3, 5, 2],
        ))
    );
    let change = RuntimeScalarMove::from_recipe(RuntimeScalarRecipe::PillarChange {
        slot,
        entity_indices: ChangeRows::Shared {
            opening: &opening,
            pillar: 1,
            range: 0..3,
        },
        to_value: 1,
    });
    assert_eq!(change.entity_indices().as_ptr(), origins[1]);
    assert!(change.entity_slices().1.is_empty());
    let swap = RuntimeScalarMove::from_recipe(RuntimeScalarRecipe::Swap {
        slot,
        entity_indices: [7, 1],
    });
    assert_eq!(swap.entity_indices(), &[7, 1]);
}
