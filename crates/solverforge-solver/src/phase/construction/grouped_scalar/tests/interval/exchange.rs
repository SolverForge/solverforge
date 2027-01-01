use super::*;
use crate::builder::{
    ScalarAssignmentBinding, ScalarGroupBindingKind, ScalarVariableSlot, ValueSource,
};
use crate::heuristic::r#move::list_kernel::RepairBudget;
use crate::heuristic::r#move::CompoundScalarMove;
use crate::planning::ScalarGroup;
use solverforge_core::domain::{EntityCollectionExtractor, EntityDescriptor, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::stream::ConstraintFactory;
use solverforge_scoring::{ConstraintSet, Director, ScoreDirector};
use std::any::TypeId;
use std::cell::Cell;
use std::collections::BTreeSet;

thread_local! {
    static WRITES: Cell<usize> = const { Cell::new(0) };
}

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

const fn roster(history: usize) -> Assignment {
    let mut rows = BASE;
    rows[0] = Some(history);
    rows
}

fn fixture<const HISTORY: usize>() -> (ValuePlan, ScalarAssignmentBinding<ValuePlan>) {
    let mut plan = ValuePlan {
        assignments: roster(HISTORY).into(),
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
        |s, e, _, v| {
            assert_eq!(HISTORY, 1, "generation must not write");
            assert_ne!(e, 0, "pinned history write");
            s.assignments[e] = v;
            WRITES.set(WRITES.get() + 1);
        },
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
                assert_eq!(s.assignments, roster(HISTORY));
                !matches!((left, x, right, y), (0, 1, 1, 1) | (5, 1, 6, 1))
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
fn exhaustive(history: usize) -> BTreeSet<Assignment> {
    let mut legal = BTreeSet::new();
    for first in 0..=7 {
        for last in first..=7 {
            let mut rows = roster(history);
            for (row, value) in rows.iter_mut().enumerate() {
                if (first..=last).contains(&DAY[row]) {
                    *value = value.map(|v| 1 - v);
                }
            }
            if rows[0] != Some(history)
                || (rows[0] == Some(1) && rows[1] == Some(1))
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
    resolve_from(BASE, trial, end)
}

fn resolve_from(
    mut rows: Assignment,
    trial: &CompoundScalarMove<ValuePlan>,
    end: usize,
) -> Assignment {
    let original = rows;
    for edit in &trial.edits()[..end] {
        let row = edit.entity_index;
        assert_eq!(rows[row], original[row], "two destinations for row {row}");
        assert_ne!(edit.to_value, original[row]);
        rows[row] = edit.to_value;
    }
    rows
}

#[test]
fn combined_exchange_matches_every_legal_assignment_after_each_interruption() {
    let (plan, group) = fixture::<0>();
    let expected = exhaustive(0);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    for (rank, rotation) in [(0, 0), (1, usize::MAX), (3, 2)] {
        let mut opts = options(rotation);
        opts.max_rematch_size = 8;
        let index = assigned_value_sequence_index(&state, opts);
        let mut drain = |cancel: usize| {
            let mut cursor = IntervalCursor::new(opts, &index, rank);
            let mut polls = 0;
            let mut interrupted = false;
            let mut proposals = Vec::new();
            loop {
                let trial = cursor.next(&index, &group, &plan, &mut state, &mut || {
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
fn large_bucket_stops_before_revalidating_the_prefix_and_retries_the_same_cut() {
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    thread_local! {
        static READS: Cell<usize> = const { Cell::new(0) };
    }
    let n = GENERATION_POLL_INTERVAL + 1;
    let plan = ValuePlan {
        assignments: (0..n).map(|row| Some(row % 2)).collect(),
        sequences: vec![0; n],
        score: None,
    };
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "ValueRow",
        |s: &ValuePlan| s.assignments.len(),
        "value",
        |s, e, _| s.assignments[e],
        |_, _, _, _| panic!("generation must not write"),
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| {
                READS.set(READS.get() + 1);
                &[0, 1]
            },
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("exchange", ScalarTarget::from_descriptor_index(0, "value"))
            .with_sequence_key(|s: &ValuePlan, e, _| Some(s.sequences[e]));
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    let opts = options(0);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    let index = assigned_value_sequence_index(&state, opts);
    let mut cursor = IntervalCursor::new(opts, &index, 0);
    READS.set(0);
    assert!(cursor
        .next(&index, &group, &plan, &mut state, &mut || READS.get() >= n)
        .is_none());
    assert_eq!(READS.get(), n);
    assert_eq!(state.index_snapshot(), before);
    READS.set(0);
    assert!(cursor
        .next(&index, &group, &plan, &mut state, &mut || READS.get() > n)
        .is_none());
    assert_eq!(READS.get(), n + GENERATION_POLL_INTERVAL - 1);
    assert_eq!(state.index_snapshot(), before);
    let trial = cursor
        .next(&index, &group, &plan, &mut state, &mut || false)
        .unwrap();
    assert_eq!(trial.prefix_ends(), Some(&[n][..]));
    assert!(endpoint(&trial, n)
        .into_iter()
        .eq((0..n).map(|row| (row, Some(1 - row % 2)))));
}

#[test]
fn pinned_residual_rejects_the_cut_but_not_the_next_atomic_exchange() {
    for pinned in [false, true] {
        let (mut plan, group) = fixture::<0>();
        if pinned {
            plan.sequences[6] = usize::MAX;
        }
        let mut state = ScalarAssignmentState::new(&group, &plan);
        state.guide_penalties = true;
        let before = state.index_snapshot();
        let mut opts = options(0);
        opts.value_candidate_limit = None;
        opts.max_rematch_size = 8;
        let index = assigned_value_sequence_index(&state, opts);
        // Rank three joins days four and five. The forbidden edge to day six
        // requires a third edit, outside the two-day cut.
        let mut cursor = IntervalCursor::new(opts, &index, 3);
        let mut draw = || {
            let trial = cursor.next(&index, &group, &plan, &mut state, &mut || false)?;
            assert_eq!(state.index_snapshot(), before);
            Some(
                trial
                    .prefix_ends()
                    .unwrap()
                    .iter()
                    .map(|&end| resolve(&trial, end))
                    .collect::<Vec<_>>(),
            )
        };
        if !pinned {
            let mut repaired = BASE;
            repaired[4..=5].fill(Some(1));
            repaired[6] = Some(0);
            assert_eq!(draw().unwrap(), [repaired]);
        }
        let mut ordinary = BASE;
        ordinary[3] = Some(0);
        let first = draw().unwrap();
        assert_eq!(first[0], ordinary);
        let actual: BTreeSet<_> = std::iter::once(first)
            .chain(std::iter::from_fn(draw))
            .flatten()
            .collect();
        let mut expected = exhaustive(0);
        if pinned {
            expected.retain(|rows| rows[6] == BASE[6]);
        }
        assert_eq!(actual, expected);
    }
}

#[test]
fn dispatch_skips_pinned_windows_without_exhausting_the_family() {
    use crate::phase::construction::grouped_scalar::assignment_block::ValueWindowCursor;

    let (mut plan, group) = fixture::<0>();
    // The first feasible swap spans days one and two, after history.
    plan.sequences[1] = usize::MAX;
    let opts = options(0).with_max_moves(usize::MAX);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    let index = assigned_value_sequence_index(&state, opts);
    let raw = ValueWindowCursor::new(opts, &index)
        .next(&index, &group, &plan, &mut state, &mut || false)
        .unwrap();
    assert_eq!(
        endpoint(&raw, raw.edits().len()),
        [(1, Some(1)), (2, Some(0))]
    );

    let mut cursor = ScalarAssignmentMoveCursor::with_pooled_state(opts, state);
    let legal = exhaustive(0);
    let mut found = false;
    while let Some(trial) = cursor.next_move_with_control(&group, &plan, &mut || false) {
        let rows = resolve(&trial, trial.edits().len());
        assert_eq!(rows[..2], BASE[..2]);
        if trial.telemetry_label() == raw.telemetry_label() {
            assert!(legal.contains(&rows));
            found = true;
        }
    }
    assert!(found);
    assert_eq!(cursor.into_state().index_snapshot(), before);
}

#[test]
fn shared_exchange_endpoint_has_one_producer_across_all_families() {
    let (plan, group) = fixture::<0>();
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
                    assert_eq!(rows[0], BASE[0], "changed pinned row: {rows:?}");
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
        assert!(exhaustive(0)
            .iter()
            .all(|rows| intervals.contains(rows) || others.contains_key(rows)));
        assert!(intervals.contains(&shared) ^ others.contains_key(&shared));
        state = cursor.into_state();
    }
}

fn director() -> ScoreDirector<ValuePlan, impl ConstraintSet<ValuePlan, SoftScore>> {
    fn rows(s: &ValuePlan) -> &[Option<usize>] {
        &s.assignments
    }
    let cost = ConstraintFactory::<ValuePlan, SoftScore>::new()
        .for_each(source(
            rows as fn(&ValuePlan) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ))
        .penalize(|v: &Option<usize>| SoftScore::of(v.unwrap_or_default() as i64))
        .named("owner one load");
    let descriptor = SolutionDescriptor::new("ValuePlan", TypeId::of::<ValuePlan>()).with_entity(
        EntityDescriptor::new("ValueRow", TypeId::of::<Option<usize>>(), "assignments")
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "ValueRow",
                "assignments",
                |s: &ValuePlan| &s.assignments,
                |s: &mut ValuePlan| &mut s.assignments,
            ))),
    );
    ScoreDirector::with_descriptor(fixture::<1>().0, (cost,), descriptor, |s, _| {
        s.assignments.len()
    })
}

fn fresh(rows: Assignment) -> SoftScore {
    SoftScore::of(-(rows.iter().filter(|&&v| v == Some(1)).count() as i64))
}

#[test]
fn pinned_history_and_far_successor_constrain_scored_exchanges_after_each_write() {
    let (plan, group) = fixture::<1>();
    let base = roster(1);
    let mut d = director();
    assert_eq!(d.calculate_score(), fresh(base));
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    let mut opts = options(0);
    opts.max_rematch_size = 8;
    let index = assigned_value_sequence_index(&state, opts);
    let mut cursor = IntervalCursor::new(opts, &index, 0);
    let mut actual = BTreeSet::new();
    let mut reference = IntervalCursor::new(opts, &index, 0);
    let mut clean = ScalarAssignmentState::new(&group, &plan);
    while let Some(mut trial) = cursor.next(
        &index,
        &group,
        d.working_solution(),
        &mut state,
        &mut || false,
    ) {
        let next = reference
            .next(&index, &group, &plan, &mut clean, &mut || false)
            .unwrap();
        let ends = trial.prefix_ends().unwrap();
        assert_eq!(Some(ends), next.prefix_ends());
        let mut best = None;
        for &end in ends {
            let rows = resolve_from(base, &trial, end);
            assert_eq!(rows, resolve_from(base, &next, end));
            assert!(actual.insert(rows));
            let score = fresh(rows);
            if best.is_none_or(|(previous, _)| score > previous) {
                best = Some((score, end));
            }
        }
        let mark = d.snapshot_score_state();
        // Request cancellation on each individual write. The director finishes
        // the atomic segment before polling, including both rows on day seven.
        for at in 1..=trial.edits().len() {
            WRITES.set(0);
            let stop = || WRITES.get() >= at;
            let mut budget = RepairBudget::new(&stop, None);
            assert_eq!(trial.trial_prefixes(&mut d, &mut budget), None);
            assert!(budget.interrupted);
            let boundary = *ends.iter().find(|&&end| end >= at).unwrap();
            assert_eq!(WRITES.get(), 2 * boundary);
            assert_eq!(d.snapshot_score_state(), mark);
            assert_eq!(d.working_solution().assignments, base);
            assert_eq!(d.working_solution().sequences, plan.sequences);
            assert_eq!(d.calculate_score(), fresh(base));
            assert_eq!(state.index_snapshot(), before);
        }
        let mut budget = RepairBudget::new(&|| false, None);
        assert_eq!(trial.trial_prefixes(&mut d, &mut budget), best);
        let (score, end) = best.unwrap();
        trial.select_prefix(end);
        let undo = trial.do_move(&mut d);
        assert_eq!(
            d.working_solution().assignments,
            resolve_from(base, &trial, end)
        );
        assert_eq!(d.calculate_score(), score);
        trial.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().assignments, base);
        assert_eq!(d.calculate_score(), fresh(base));
    }
    assert!(reference
        .next(&index, &group, &plan, &mut clean, &mut || false)
        .is_none());
    assert_eq!(actual, exhaustive(1));
}
