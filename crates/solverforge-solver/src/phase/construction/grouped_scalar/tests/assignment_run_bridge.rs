use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::construction::grouped_scalar::{
    assignment_candidate::ScalarAssignmentMoveOptions, assignment_stream::Probes,
    assignment_value_index::assigned_value_sequence_index,
};
use crate::phase::control::GENERATION_POLL_INTERVAL as INTERVAL;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;

#[derive(Clone, Debug)]
struct Plan {
    values: Vec<usize>,
    rows: Vec<Option<usize>>,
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
            values_for_entity: |s: &Plan, _, _| &s.values,
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("rows", ScalarTarget::from_descriptor_index(0, "value"))
            .with_sequence_key(|s: &Plan, row, _| Some(usize::MAX - (s.rows.len() - 1 - row)));
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    group
}

struct StopAfterDonors {
    probes: usize,
    donors: usize,
}

impl Discovery for StopAfterDonors {
    fn poll(&mut self) -> bool {
        self.probes == self.donors
    }

    fn probe(&mut self) {
        self.probes += 1;
    }

    fn probes(&mut self) -> Probes<'_> {
        Probes::default()
    }
}

#[test]
fn bridge_interrupts_last_domain_and_final_overlay_then_retries_in_order() {
    let group = binding();
    for (donors, target) in [(2, INTERVAL), (INTERVAL, 1)] {
        let mut plan = Plan {
            values: (0..=target).collect(),
            rows: vec![Some(0); donors + 2],
            score: None,
        };
        plan.rows[0] = Some(target);
        plan.rows[donors + 1] = Some(target);
        let mut state = ScalarAssignmentState::new(&group, &plan);
        state.sequence_target = Some(target);
        let before = state.index_snapshot();
        let mut opts =
            ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 1, 0);
        opts.max_rematch_size = donors;
        let index = assigned_value_sequence_index(&state, opts);
        let mut cursor = ValueBlockReassignmentCursor::new(opts, &index);
        let mut stop = StopAfterDonors { probes: 0, donors };
        assert!(cursor
            .run_bridge(&index, &group, &plan, &mut state, &mut stop)
            .is_none());
        assert_eq!(stop.probes, donors);
        assert_eq!(state.index_snapshot(), before);
        let candidate = cursor
            .run_bridge(&index, &group, &plan, &mut state, &mut || false)
            .unwrap()
            .unwrap();
        assert_eq!(candidate.edits().len(), donors);
        for (row, edit) in candidate.edits().iter().enumerate() {
            assert_eq!((edit.entity_index, edit.to_value), (row + 1, Some(target)));
        }
        cursor.options.value_candidate_limit = Some(target);
        assert!(cursor
            .run_bridge(&index, &group, &plan, &mut state, &mut || false)
            .unwrap()
            .is_none());
        assert_eq!(state.index_snapshot(), before);
    }
}
