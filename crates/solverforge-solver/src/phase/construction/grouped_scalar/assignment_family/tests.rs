use super::super::assignment_candidate::normalized_move_key;
use super::super::ScalarAssignmentMoveCursor;
use super::AssignmentMoveFamily::{PairedReassignment, Reassignment, Rematch, Swap};
use super::{ScalarAssignmentMoveOptions, FAMILY_COUNT};
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use crate::stats::choice::{Ledger, Trial};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;

#[derive(Clone)]
struct Plan {
    values: [Option<usize>; 2],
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
fn capped_opening_charges_shared_swap_only_to_first_yield() {
    let plan = Plan {
        values: [Some(0), Some(1)],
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
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let spec = ScalarGroup::assignment("shared", ScalarTarget::from_descriptor_index(0, "value"));
    let mut group = bind_scalar_groups(vec![spec], &[slot]).remove(0);
    group
        .assignment_mut()
        .unwrap()
        .target_mut()
        .set_construction_binding_index(0);
    let ScalarGroupBindingKind::Assignment(binding) = group.kind else {
        panic!("expected assignment")
    };
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 2, 0);
    let mut cursor = ScalarAssignmentMoveCursor::new(&binding, &plan, options);
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    work.start_step();

    // Both rows must flip in any two-row edit. Rematch offers it first;
    // Swap and PairedReassignment rediscover it before the next unique edit.
    for (turn, trial) in [Trial::Retain(0), Trial::Reject].into_iter().enumerate() {
        let candidate = cursor
            .pull_family(&binding, &plan, &mut || false, &mut work)
            .unwrap();
        if turn == 0 {
            assert_eq!(
                normalized_move_key(&candidate),
                [(0, 0, 0, Some(1)), (0, 1, 0, Some(0))]
            );
        } else {
            assert_eq!(candidate.edits().len(), 1);
        }
        work.attempt(0, 0, true, false);
        work.trial(0, candidate.edits().len() as u128, true);
        work.consume(0, trial);
    }
    assert!(cursor
        .pull_family(&binding, &plan, &mut || false, &mut work)
        .is_none());
    work.attempt(0, 0, false, false);
    work.consume(0, Trial::Unscored);
    work.commit(0, None, |_, _, counts| counts.direct_gain += 1);

    let lanes = &work.report.nodes[0][1..];
    for family in [Rematch, Swap, PairedReassignment, Reassignment] {
        let lane = &lanes[family as usize];
        let duplicate = matches!(family, Swap | PairedReassignment);
        assert_eq!(lane.attempts, 1, "{family:?}");
        assert_eq!(lane.duplicate, u64::from(duplicate));
        assert_eq!(lane.evaluated, u64::from(!duplicate));
        assert_eq!(lane.work.scores, u128::from(!duplicate));
        assert_eq!(lane.work.undos, lane.work.scores);
        assert_eq!(lane.committed, u64::from(family == Rematch));
        assert_eq!(lane.direct_gain, u128::from(family == Rematch));
    }
    assert_eq!(lanes.iter().map(|lane| lane.work.scores).sum::<u128>(), 2);
}
