use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::construction::grouped_scalar::assignment_value_index::assigned_value_sequence_index;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;
use std::cell::Cell;

#[derive(Clone, Debug)]
struct Plan {
    rows: Vec<Option<usize>>,
    keys: Vec<usize>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
}

fn binding() -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |s: &Plan| s.rows.len(),
        "value",
        |s, e, _| s.rows[e],
        |s, e, _, v| s.rows[e] = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, row, _| {
                READS.set(READS.get() + 1);
                if row % 3 == 1 {
                    &[0, 1]
                } else {
                    &[0, 1, 2]
                }
            },
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("rows", ScalarTarget::from_descriptor_index(0, "value"))
            .with_sequence_key(|s: &Plan, row, _| Some(s.keys[row]));
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    group
}

#[test]
fn interrupted_overlap_and_overlay_retry_the_same_full_window() {
    use crate::phase::control::GENERATION_POLL_INTERVAL as N;
    let group = binding();
    let mut plan = Plan {
        rows: vec![Some(0); 2 * N],
        keys: vec![0; 2 * N],
        score: None,
    };
    plan.rows.push(Some(1));
    plan.keys.push(1);
    let opts =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let index = assigned_value_sequence_index(&state, opts);
    let mut cursor = ValueWindowCursor::new(opts, &index);
    READS.set(0);
    for threshold in [N, 2 * N + 2] {
        assert!(cursor
            .next(&index, &group, &plan, &mut state, &mut || READS.get()
                >= threshold)
            .is_none());
        assert_eq!((cursor.start_pos, cursor.len), (0, 2));
        assert!(READS.get() >= threshold);
    }
    let winner = cursor
        .next(&index, &group, &plan, &mut state, &mut || false)
        .unwrap();
    assert!(winner
        .edits()
        .iter()
        .map(|edit| edit.entity_index)
        .eq(0..=2 * N));
}

#[test]
fn overlapping_windows_match_full_rescans_with_one_discovery_read_per_row_and_target() {
    let group = binding();
    let mut plan = Plan {
        rows: vec![Some(0); 67],
        keys: vec![12; 67],
        score: None,
    };
    plan.rows
        .extend([Some(1), Some(2), Some(0), Some(1), Some(2), Some(0)]);
    plan.keys.extend([12, 21, 33, 40, 40, 51]);
    for offset in [0, 1, 5] {
        let mut opts = ScalarAssignmentMoveOptions::for_selector(
            ScalarGroupLimits::new(),
            None,
            usize::MAX,
            offset,
        );
        opts.max_depth = 3;
        opts.max_rematch_size = 4;
        let mut state = ScalarAssignmentState::new(&group, &plan);
        let index = assigned_value_sequence_index(&state, opts);
        let keys = &index.sequence_keys;
        let mut short = ValueWindowCursor::new(opts, &index);
        let mut long = ValueLongWindowCursor::new(opts, &index);
        let mut block = ValueBlockReassignmentCursor::new(opts, &index);
        for (family, min, max) in [(0, 2, 3usize), (1, 4, 4), (2, 2, 3)] {
            let kind = if family == 2 {
                ValuePairKind::Directed
            } else {
                ValuePairKind::Unordered
            };
            let mut pairs = window_pairs(&index, kind, opts);
            let mut expected = Vec::new();
            while let Some((a, b)) = pairs.current(&index.values) {
                for start in 0..keys.len() {
                    for len in min..=max.min(keys.len() - start) {
                        let mut edits = Vec::new();
                        for key in keys.window(start, len) {
                            for (from, to) in [(a, b), (b, a)] {
                                if let Some(rows) = state.sequence_rows(from, key) {
                                    for &row in rows {
                                        if group.value_is_legal(&plan, row, Some(to)) {
                                            edits.push((row, Some(to)));
                                        }
                                    }
                                }
                                if family == 2 {
                                    break;
                                }
                            }
                        }
                        if edits.len() >= 2 {
                            expected.push(edits);
                        }
                    }
                }
                pairs.advance();
            }
            assert!(!expected.is_empty());
            READS.set(0);
            let mut actual = Vec::new();
            while let Some(mov) = match family {
                0 => short.next(&index, &group, &plan, &mut state, &mut || false),
                1 => long.next(&index, &group, &plan, &mut state, &mut || false),
                _ => block.next(&index, &group, &plan, &mut state, &mut || false),
            } {
                actual.push(
                    mov.edits()
                        .iter()
                        .map(|e| (e.entity_index, e.to_value))
                        .collect::<Vec<_>>(),
                );
            }
            assert_eq!(actual, expected);
            // Every row has two other targets. The overlay checks each emitted edit once.
            let overlay = expected.iter().map(Vec::len).sum::<usize>();
            assert_eq!(READS.get(), 2 * plan.rows.len() + overlay);
        }
    }
}
