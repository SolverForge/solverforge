use super::super::assignment_stream::Probes;
use super::*;
use crate::builder::{ScalarGroupBinding, ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::control::GENERATION_POLL_INTERVAL as N;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;

#[derive(Clone, Debug)]
struct Plan {
    values: Vec<usize>,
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

#[derive(Default)]
struct Control {
    polls: usize,
    cancel: usize,
    probes: usize,
}

impl Discovery for Control {
    fn poll(&mut self) -> bool {
        self.polls += 1;
        self.polls == self.cancel
    }

    fn probes(&mut self) -> Probes<'_> {
        Probes::default()
    }

    fn probe(&mut self) {
        self.probes += 1;
    }
}

fn cursor() -> EntityValueCursor {
    let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    options.required_scarcity_ordering = true;
    options.value_candidate_limit = Some(2 * N + 1);
    EntityValueCursor {
        entities: vec![0],
        entity_pos: 0,
        values: Vec::new(),
        value_pos: 0,
        value_degrees: [(1, 2), (2, 1), (3, 1)].into_iter().collect(),
        options,
        kind: AssignmentMoveKind::Required,
        pass: AssignmentPass::Direct,
    }
}

#[test]
fn small_scarcity_sort_keeps_binding_ties_without_extra_polls() {
    let mut cursor = cursor();
    cursor.values = vec![5, 3, 1, 2, 3, 0];
    let mut scratch = None;
    cursor
        .rank_scarcity(&mut scratch, &mut || panic!("small domain"))
        .unwrap();
    assert!(scratch.is_none());
    assert_eq!(cursor.values, [3, 2, 3, 1, 5, 0]);
}

#[test]
fn interrupted_binding_and_scarcity_retry_the_same_row_from_scratch() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |_: &Plan| 2,
        "value",
        |_, _, _| None,
        |_, _, _, _| unreachable!(),
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2, 3, 4],
        },
        true,
    )
    .with_candidate_values(|plan, _, _| &plan.values);
    let spec = ScalarGroup::assignment("rows", ScalarTarget::from_descriptor_index(0, "value"))
        .with_required_entity(|_, _| true)
        .with_capacity_key(|_, _, value| Some(value))
        .with_value_order(|_, _, value| i64::from(value != 3));
    let ScalarGroupBindingKind::Assignment(group) = ScalarGroupBinding::bind(spec, &[slot]).kind
    else {
        panic!("expected assignment");
    };
    let plan = Plan {
        values: (0..2 * N + 2).map(|i| i % 5).collect(),
        score: None,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut expected = Vec::new();
    let mut binding_polls = 0;
    let limit = cursor().options.value_candidate_limit;
    group
        .candidate_values_observed(&plan, 0, limit, &mut expected, || {
            binding_polls += 1;
            false
        })
        .unwrap();
    assert!(binding_polls >= 2);
    assert_eq!(expected.len(), 2 * N + 1);
    let degrees = cursor().value_degrees;
    expected.sort_by_key(|value| degrees.get(value).copied().unwrap_or(usize::MAX));

    // One row poll precedes the binding. Three chunks each build and drain the heap.
    let before_rank = 1 + binding_polls;
    for cancel in [3, before_rank + 2, before_rank + 5] {
        let mut cursor = cursor();
        cursor.entities.push(1);
        let mut control = Control {
            cancel,
            ..Control::default()
        };
        let mut edits = Vec::new();
        assert!(cursor
            .next(&group, &plan, &mut state, &mut edits, &mut control)
            .is_none());
        assert_eq!((control.polls, control.probes), (cancel, 1));
        assert!(cursor.values.is_empty());
        assert_eq!((cursor.entity_pos, cursor.value_pos), (0, 0));
        let storage = |state: &ScalarAssignmentState| {
            let heap = state.scarcity.as_ref().unwrap();
            (heap.as_slice().as_ptr(), heap.capacity())
        };
        let interrupted = (cancel > before_rank).then(|| {
            assert!(!state.scarcity.as_ref().unwrap().is_empty());
            storage(&state)
        });
        let mov = cursor
            .next(&group, &plan, &mut state, &mut edits, &mut control)
            .expect("retry must yield the first free value");
        assert_eq!(mov.edits()[0].to_value, Some(3));
        assert_eq!(cursor.values, expected);
        assert_eq!(control.probes, 2);
        let scratch = storage(&state);
        assert!(scratch.1 >= expected.len());
        if let Some(previous) = interrupted {
            assert_eq!(scratch, previous);
        }
        assert!(state.scarcity.as_ref().unwrap().is_empty());

        cursor.resume_after_placement(0);
        cursor.value_degrees.insert(1, 0);
        let next = cursor
            .next(&group, &plan, &mut state, &mut edits, &mut control)
            .expect("the next row must use fresh degrees");
        assert_eq!(next.edits()[0].to_value, Some(1));
        assert_eq!(control.probes, 3);
        assert_eq!(storage(&state), scratch);
    }
}
