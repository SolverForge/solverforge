use super::*;
use crate::builder::{
    ScalarAssignmentBinding, ScalarGroupBindingKind, ScalarVariableSlot, ValueSource,
};
use crate::heuristic::r#move::CompoundScalarMove;
use crate::planning::ScalarGroup;
use std::collections::BTreeSet;

type Assignment = [Option<usize>; 10];
const BASE: Assignment = [
    Some(0),
    Some(0),
    Some(1),
    Some(1),
    Some(0),
    Some(0),
    Some(1),
    Some(0),
    Some(1),
    None,
];
const DAY: [usize; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 7, 3];

fn fixture() -> (ValuePlan, ScalarAssignmentBinding<ValuePlan>) {
    let mut plan = ValuePlan {
        assignments: BASE.into(),
        sequences: DAY.into(),
        score: None,
    };
    // ValuePlan's pin sentinel denotes the history immediately before day one.
    plan.sequences[0] = usize::MAX;
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "ValueRow",
        |s: &ValuePlan| s.assignments.len(),
        "value",
        |s, e, _| s.assignments[e],
        |_, _, _, _| panic!("generation must not write"),
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("exchange", ScalarTarget::from_descriptor_index(0, "value"))
            .with_required_entity(|_: &ValuePlan, e| e < 8)
            .with_sequence_key(|_, e, _| Some(DAY[e]))
            .with_capacity_key(|_, e, v| Some(2 * DAY[e] + v))
            .with_assignment_rule(|s, left, x, right, y| {
                assert_eq!(s.assignments, BASE);
                (left, x, right, y) != (5, 1, 6, 1)
            });
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    (plan, group)
}

// Enumerate closed day ranges independently of the cursor and overlay. Only
// the final capacity counts matter: neither half of day seven can move alone.
fn exhaustive() -> BTreeSet<Assignment> {
    let mut legal = BTreeSet::new();
    for first in 0..=7 {
        for last in first..=7 {
            let mut rows = BASE;
            for (row, value) in rows.iter_mut().enumerate() {
                if (first..=last).contains(&DAY[row]) {
                    *value = value.map(|v| 1 - v);
                }
            }
            if rows[0] != BASE[0]
                || rows[..8].contains(&None)
                || rows[7] == rows[8]
                || (rows[5] == Some(1) && rows[6] == Some(1))
            {
                continue;
            }
            legal.insert(rows);
        }
    }
    legal
}

fn resolve(trial: &CompoundScalarMove<ValuePlan>, end: usize) -> Assignment {
    let mut rows = BASE;
    for edit in &trial.edits()[..end] {
        let row = edit.entity_index;
        assert_eq!(rows[row], BASE[row], "two destinations for row {row}");
        assert_ne!(edit.to_value, BASE[row]);
        rows[row] = edit.to_value;
    }
    rows
}

#[test]
fn combined_exchange_matches_every_legal_assignment_after_each_interruption() {
    let (plan, group) = fixture();
    let expected = exhaustive();
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    for (rank, rotation) in [(0, 0), (1, usize::MAX), (3, 2)] {
        let mut opts = options(rotation);
        opts.max_rematch_size = 8;
        let index = assigned_value_sequence_index(&state, opts);
        let mut drain = |cancel: usize| {
            let mut cursor = IntervalCursor::new(opts, &index, rank);
            let mut scratch = Vec::new();
            let mut polls = 0;
            let mut interrupted = false;
            let mut proposals = Vec::new();
            loop {
                let trial =
                    cursor.next(&index, &group, &plan, &mut state, &mut scratch, &mut || {
                        polls += 1;
                        polls == cancel
                    });
                assert_eq!(state.index_snapshot(), before);
                if !interrupted && polls == cancel {
                    assert!(trial.is_none());
                    interrupted = true;
                    continue;
                }
                let Some(trial) = trial else { break };
                let ends = trial.prefix_ends().unwrap();
                assert_eq!(ends.last(), Some(&trial.edits().len()));
                proposals.push(
                    ends.iter()
                        .map(|&end| resolve(&trial, end))
                        .collect::<Vec<_>>(),
                );
            }
            assert_eq!(interrupted, cancel != 0);
            (proposals, polls)
        };
        let (baseline, polls) = drain(0);
        if rank == 1 {
            let mut promoted = BASE;
            promoted[2..=3].fill(Some(0));
            assert_eq!(baseline[0], [promoted]);
        }
        let mut actual = BTreeSet::new();
        for &rows in baseline.iter().flatten() {
            assert!(
                actual.insert(rows),
                "same-family duplicate: rank={rank}, {rows:?}"
            );
        }
        assert_eq!(actual, expected);
        for cancel in 1..=polls {
            assert_eq!(drain(cancel).0, baseline, "rank={rank}, poll={cancel}");
        }
    }
}

#[test]
fn shared_exchange_endpoint_has_one_producer_across_all_families() {
    let (plan, group) = fixture();
    let mut opts = options(0).with_max_moves(usize::MAX);
    opts.max_rematch_size = 8;
    use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
    use crate::stats::choice::{Ledger, Trial};
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    work.protect_effects = true;
    work.learn_family = true;
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut shared = BASE;
    shared[2..=3].fill(Some(0));
    for rank in 0..=1 {
        work.start_step();
        work.slot(0);
        assert_eq!(work.interval_rank(), rank);
        let mut cursor =
            ScalarAssignmentMoveCursor::with_pooled_state(opts, state).with_interval_prefixes(true);
        let mut intervals = BTreeSet::new();
        let mut others = std::collections::BTreeMap::new();
        while let Some(mut trial) = cursor.pull_family(&group, &plan, &mut || false, &mut work) {
            work.attempt(0, 0, true, false);
            work.consume(0, Trial::Reject);
            if let Some(ends) = trial.prefix_ends() {
                let mut selected = ends[0];
                for &end in ends {
                    let rows = resolve(&trial, end);
                    if rows == shared {
                        selected = end;
                    }
                    assert!(intervals.insert(rows), "duplicate interval {rows:?}");
                }
                let rows = resolve(&trial, selected);
                trial.select_prefix(selected);
                assert!(trial.is_doable_on(&plan));
                assert_eq!(resolve(&trial, trial.edits().len()), rows);
            } else {
                let rows = resolve(&trial, trial.edits().len());
                assert_eq!(
                    others.insert(rows, trial.telemetry_label()),
                    None,
                    "duplicate ordinary move {rows:?}"
                );
            }
        }
        work.attempt(0, 0, false, false);
        work.consume(0, Trial::Reject);
        assert!(intervals.iter().all(|rows| !others.contains_key(rows)));
        assert!(exhaustive()
            .iter()
            .all(|rows| intervals.contains(rows) || others.contains_key(rows)));
        assert!(intervals.contains(&shared) ^ others.contains_key(&shared));
        state = cursor.into_state();
    }
}
