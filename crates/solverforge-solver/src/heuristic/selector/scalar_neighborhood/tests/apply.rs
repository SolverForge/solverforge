use crate::heuristic::selector::pillar_support::{PillarRows, SwapRows};
use std::cell::RefCell;

use super::super::r#move::{RuntimeScalarMove, RuntimeScalarMoveUndo};
use super::super::spec::RuntimeScalarRecipe;
use super::{scalar_director, Plan};
use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::builder::{ScalarVariableSlot, ValueSource};
use crate::heuristic::r#move::Move;
use solverforge_config::RecreateHeuristicType;

thread_local! {
    static READS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static WRITES: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

fn tracked_slot() -> ScalarVariableSlot<Plan> {
    ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, row, _| {
            READS.with_borrow_mut(|reads| reads.push(row));
            plan.values[row]
        },
        |plan, row, _, value| {
            WRITES.with_borrow_mut(|writes| writes.push(row));
            plan.values[row] = value;
        },
        ValueSource::Empty,
        true,
    )
}

#[test]
fn scalar_swap_reads_each_value_once_and_undo_only_writes() {
    let native = tracked_slot();
    let mov = RuntimeScalarMove::from_recipe(RuntimeScalarRecipe::Swap {
        slot: ScalarSlotRef::Static(&native),
        entity_indices: [2, 0],
    });
    let mut director = scalar_director(vec![Some(1), Some(2), None], vec![]);
    let undo = mov.do_move(&mut director);
    assert_eq!(director.working_solution().values, [None, Some(2), Some(1)]);
    assert_eq!(READS.take(), [2, 0]);
    assert_eq!(WRITES.take(), [2, 0]);
    mov.undo_move(&mut director, undo);
    assert_eq!(director.working_solution().values, [Some(1), Some(2), None]);
    assert!(READS.take().is_empty());
    assert_eq!(WRITES.take(), [2, 0]);
}

#[test]
fn spilled_pillar_journal_restores_distinct_values_in_recipe_order() {
    let native = tracked_slot();
    let indices = [8, 3, 5, 2, 6, 1, 7, 4, 0];
    let left = vec![8, 3, 5];
    let right = vec![2, 6, 1, 7, 4, 0];
    let origins = [left.as_ptr(), right.as_ptr()];
    let opening = PillarRows::pair(left, right);
    let mov = RuntimeScalarMove::from_recipe(RuntimeScalarRecipe::PillarSwap {
        slot: ScalarSlotRef::Static(&native),
        rows: SwapRows::full(&opening, [0, 1]),
    });
    let mut director = scalar_director((0..9).map(Some).collect(), vec![]);
    let undo = mov.do_move(&mut director);
    let RuntimeScalarMoveUndo::Many(values) = &undo else {
        unreachable!()
    };
    assert!(values.spilled());
    assert!(values.iter().copied().eq(indices.iter().copied().map(Some)));
    assert_eq!(READS.take(), indices);
    assert_eq!(WRITES.take(), indices);
    assert_eq!(
        director.working_solution().values,
        [8, 8, 8, 2, 8, 2, 8, 8, 2].map(Some)
    );
    mov.undo_move(&mut director, undo);
    assert!(READS.take().is_empty());
    assert_eq!(WRITES.take(), indices);
    assert_eq!(mov.entity_slices().0.as_ptr(), origins[0]);
    assert_eq!(mov.entity_slices().1.as_ptr(), origins[1]);
    assert!(director
        .working_solution()
        .values
        .iter()
        .copied()
        .eq((0..9).map(Some)));
}

#[test]
fn skipped_ruin_does_not_restore_nonempty_recipe_indices() {
    let native = tracked_slot();
    let mov = RuntimeScalarMove::from_recipe(RuntimeScalarRecipe::RuinRecreate {
        slot: ScalarSlotRef::Static(&native),
        entity_indices: vec![1, 0],
        value_candidate_limit: None,
        recreate_heuristic_type: RecreateHeuristicType::FirstFit,
    });
    let mut director = scalar_director(vec![None, None], vec![]);
    let undo = mov.do_move(&mut director);
    assert_eq!(READS.take(), [1, 0]);
    mov.undo_move(&mut director, undo);
    assert!(READS.take().is_empty());
    assert!(WRITES.take().is_empty());
}
