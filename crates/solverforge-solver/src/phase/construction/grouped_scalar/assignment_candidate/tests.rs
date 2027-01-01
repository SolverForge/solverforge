use super::super::assignment_state::ScalarAssignmentState;
use super::*;
use crate::builder::{ScalarGroupBinding, ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;
use std::cell::RefCell;

const CHUNKS: usize = 16;
const ROWS: usize = CHUNKS * GENERATION_POLL_INTERVAL;

thread_local! {
    static READS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Debug)]
struct Plan;

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<SoftScore> {
        None
    }

    fn set_score(&mut self, _: Option<SoftScore>) {}
}

fn binding() -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |_: &Plan| ROWS,
        "value",
        |_, row, _| (!row.is_multiple_of(5)).then_some(0),
        |_, _, _, _| unreachable!(),
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0],
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("rows", ScalarTarget::from_descriptor_index(0, "value"))
            .with_required_entity(|_, _| true)
            .with_position_key(|_, row| (row % 7) as i64)
            .with_entity_order(|_, row| {
                READS.with_borrow_mut(|reads| reads.push(row));
                -((row % 3) as i64)
            });
    let ScalarGroupBindingKind::Assignment(group) =
        ScalarGroupBinding::bind(declaration, &[slot]).kind
    else {
        panic!()
    };
    group
}

fn stop_at(cutoff: usize) -> impl FnMut() -> bool {
    let mut polls = 0;
    move || {
        polls += 1;
        polls == cutoff
    }
}

#[test]
fn entity_ranking_reads_only_eligible_keys_once_and_breaks_ties_by_row() {
    let group = binding();
    let eligible = |row: usize| !row.is_multiple_of(5);
    // Exceed the combined scan and output polls to require observation inside the sort.
    let mut stop = stop_at(2 * CHUNKS + 3);
    assert!(ordered_entities(&group, &Plan, eligible, &mut stop).is_none());
    READS.with_borrow_mut(Vec::clear);
    let actual = ordered_entities(&group, &Plan, eligible, &mut || false).unwrap();
    let mut expected: Vec<_> = (0..ROWS).filter(|&row| eligible(row)).collect();
    READS.with_borrow(|reads| assert_eq!(reads, &expected));
    expected.sort_by_key(|&row| -((row % 3) as i64));
    assert_eq!(actual, expected);
}

#[test]
fn interrupted_position_fill_sort_and_cached_rotation_discard_partial_order() {
    let group = binding();
    let mut state = ScalarAssignmentState::new(&group, &Plan);
    let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    let mut expected: Vec<_> = (0..ROWS).filter(|row| !row.is_multiple_of(5)).collect();
    expected.sort_by_key(|&row| (row % 7, -((row % 3) as i64)));

    // One poll per key chunk, a boundary poll, then one per fill chunk before sorting.
    for cutoff in [2, CHUNKS + 3, 2 * CHUNKS + 3] {
        assert!(state
            .position_order(&group, &Plan, options, &mut stop_at(cutoff))
            .is_none());
        assert!(state.positions.is_none());
    }
    assert_eq!(
        state.position_order(&group, &Plan, options, &mut || false),
        Some(expected.as_slice())
    );
    options.entity_offset = ROWS / 2;
    assert!(state
        .position_order(&group, &Plan, options, &mut stop_at(2))
        .is_none());
    assert!(state.positions.is_none());
    for offset in [ROWS / 2, 1, ROWS - 1] {
        options.entity_offset = offset;
        let rotation = offset % expected.len();
        expected.rotate_left(rotation);
        assert_eq!(
            state.position_order(&group, &Plan, options, &mut || false),
            Some(expected.as_slice())
        );
        expected.rotate_right(rotation);
    }
}
