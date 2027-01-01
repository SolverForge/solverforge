use super::super::assignment_stream::Probes;
use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;

const WIDTH: usize = 32;

#[derive(Clone)]
struct Plan {
    values: Vec<Option<usize>>,
    domains: Vec<[usize; 2]>,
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
struct Stop {
    polls: usize,
    at: usize,
    domains: usize,
    last_domain_poll: usize,
}

impl Discovery for Stop {
    fn poll(&mut self) -> bool {
        self.polls += 1;
        self.polls == self.at
    }

    fn probe(&mut self) {
        self.domains += 1;
        self.last_domain_poll = self.polls;
    }

    fn probes(&mut self) -> Probes<'_> {
        Probes::default()
    }
}

#[test]
fn ejection_retries_the_same_nonzero_attempt_after_each_window_scan_stops() {
    let plan = Plan {
        values: (0..=WIDTH).map(Some).collect(),
        domains: (0..=WIDTH).map(|row| [row, row + WIDTH + 1]).collect(),
        score: None,
    };
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, row, _| plan.values[row],
        |plan, row, _, value| plan.values[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |plan: &Plan, row, _| &plan.domains[row],
        },
        true,
    )
    .with_candidate_values(|plan, row, _| &plan.domains[row]);
    let spec = ScalarGroup::assignment("cycle", ScalarTarget::from_descriptor_index(0, "value"))
        .with_required_entity(|_: &Plan, row| row == WIDTH)
        .with_capacity_key(|_, _, value| Some(value));
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!("expected assignment");
    };
    let mut options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 8, 0);
    options.max_rematch_size = WIDTH;
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let open = |state: &mut ScalarAssignmentState| {
        let mut cursor =
            CycleWindowCursor::ejection(&group, &plan, state, options, &mut || false).unwrap();
        cursor.start = 1;
        cursor.len = WIDTH;
        cursor.variant = 1;
        cursor
    };
    let mut baseline = Stop::default();
    let expected = open(&mut state)
        .next(&group, &plan, &mut state, &mut baseline)
        .unwrap();
    assert_eq!(expected.edits().len(), WIDTH);
    assert_eq!(baseline.domains, WIDTH);
    assert!(baseline.polls - baseline.last_domain_poll >= WIDTH);

    // Required-row search, empty overlay construction, then final compaction.
    for (at, domains) in [
        (WIDTH / 2, 0),
        (WIDTH + WIDTH / 2, 0),
        (baseline.polls - WIDTH / 2, WIDTH),
    ] {
        let mut cursor = open(&mut state);
        let mut stop = Stop {
            at,
            ..Stop::default()
        };
        assert!(cursor.next(&group, &plan, &mut state, &mut stop).is_none());
        assert_eq!(stop.domains, domains);
        assert_eq!((cursor.start, cursor.len, cursor.variant), (1, WIDTH, 1));
        let mut retry = Stop::default();
        let actual = cursor.next(&group, &plan, &mut state, &mut retry).unwrap();
        assert_eq!(retry.domains, WIDTH);
        assert_eq!(cursor.variant, 2);
        assert_eq!(actual.edits().len(), WIDTH);
        for (edit, reference) in actual.edits().iter().zip(expected.edits()) {
            assert_eq!(edit.entity_index, reference.entity_index);
            assert_eq!(edit.to_value, reference.to_value);
        }
    }
}
