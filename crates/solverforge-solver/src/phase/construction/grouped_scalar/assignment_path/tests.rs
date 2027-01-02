use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;

#[derive(Clone)]
struct Plan {
    values: [Option<usize>; 4],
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

#[test]
fn cancelled_and_rejected_rematches_preserve_the_staged_occupant() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, row, _| plan.values[row],
        |plan, row, _, value| plan.values[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2],
        },
        true,
    )
    .with_candidate_values(|_, row, _| match row {
        0 => &[0, 2],
        1 => &[0, 1],
        2 => &[1],
        _ => &[0],
    });
    let spec = ScalarGroup::assignment("rollback", ScalarTarget::from_descriptor_index(0, "value"))
        .with_required_entity(|_: &Plan, row| row != 0)
        .with_capacity_key(|_, _, value| Some(value));
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!("expected assignment")
    };
    let plan = Plan {
        values: [Some(2), Some(0), Some(1), None],
        score: None,
    };
    let state = ScalarAssignmentState::new(&group, &plan);
    let search = AugmentingPathSearch::new(
        &group,
        &plan,
        ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new()),
        AssignmentMoveIntent::required(),
    );
    let mut overlay = AssignmentPathOverlay::default();
    let root = overlay.checkpoint();
    overlay.set_value(&state, 0, Some(0));
    let mut edits = vec![group.target().compound_edit(0, Some(0))];
    let mut visiting = FastSet::default();
    let mut blockers = Vec::new();
    // Row 3 evicts optional row 0, then tries to move row 1 onto immovable row 2.
    // Interrupt each poll in turn and retry on the same staged prefix.
    for stop_at in 1.. {
        let mut polls = 0;
        let mut work =
            AssignmentPathWork::new(&mut overlay, &mut visiting, &mut edits, &mut blockers);
        assert!(!search.discover(
            &state,
            AssignmentRequest::root(3, 0, 2),
            &mut work,
            &mut || {
                polls += 1;
                polls == stop_at
            }
        ));
        assert_eq!(
            [0, 1, 2, 3].map(|row| overlay.current_value(&state, row)),
            [Some(0), Some(0), Some(1), None]
        );
        assert_eq!(overlay.touch_count(), 1);
        assert_eq!(edits.len(), 1);
        assert_eq!((edits[0].entity_index, edits[0].to_value), (0, Some(0)));
        assert!(visiting.is_empty());
        if polls < stop_at {
            assert!(polls > 2);
            break;
        }
    }
    overlay.rollback(root);
    assert_eq!(
        [0, 1, 2, 3].map(|row| overlay.current_value(&state, row)),
        plan.values
    );
}
