use super::*;
use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
use crate::stats::choice::{Ledger, Trial};

struct StopAfter(usize);
impl crate::stats::choice::Observe for StopAfter {
    fn stopped(&mut self) -> bool {
        self.0 = self.0.saturating_sub(1);
        self.0 == 0
    }
}

#[test]
fn ordered_root_collection_honors_stop_before_sorting() {
    use AssignmentMoveFamily::*;
    let (binding, mut plan) = fixture("ordered");
    plan.values = vec![None; 1024];
    let mut options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    options.required_scarcity_ordering = false;
    for family in [OptionalAssign, Required] {
        let state = ScalarAssignmentState::new(&binding, &plan);
        let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
            options, family, family, false, state,
        );
        let mut control = StopAfter(2);
        assert!(
            cursor
                .open_family_cursor(
                    &binding,
                    &plan,
                    family,
                    options,
                    &mut || false,
                    &mut control
                )
                .is_none(),
            "{family:?}"
        );
        assert_eq!(control.0, 0);
        assert!(cursor
            .open_family_cursor(&binding, &plan, family, options, &mut || false, &mut ())
            .is_some());
    }
}

#[test]
fn rejected_pair_cycle_and_transfer_scans_do_not_exhaust_on_stop() {
    use AssignmentMoveFamily::*;
    let (binding, mut plan) =
        fixture_with("rejected", |s| s.with_position_key(|_, row| row as i64));
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), Some(1), usize::MAX, 0);
    for family in [
        SequenceWindow,
        Swap,
        Rematch,
        PairedReassignment,
        AugmentingRematch,
        EjectionReinsert,
        OptionalTransfer,
    ] {
        // Identical assignments exclude swaps and rotations; the candidate
        // limit leaves only the current value for paired edits. Empty targets
        // with no sources must not bypass cancellation either.
        plan.values = vec![
            if family == OptionalTransfer {
                None
            } else {
                Some(0)
            };
            2048
        ];
        let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
            options,
            family,
            family,
            false,
            ScalarAssignmentState::new(&binding, &plan),
        );
        let before = cursor.state.index_snapshot();
        {
            let mut opening = StopAfter(2);
            assert!(
                cursor
                    .open_family_cursor(
                        &binding,
                        &plan,
                        family,
                        options,
                        &mut || false,
                        &mut opening
                    )
                    .is_none(),
                "{family:?} ignored stop during open"
            );
            assert_eq!(opening.0, 0);
            assert_eq!(cursor.state.index_snapshot(), before);
        }
        // Force the next interruption to occur during discovery, not opening.
        cursor.family_slots[0].cursor = cursor
            .open_family_cursor(&binding, &plan, family, options, &mut || false, &mut ())
            .unwrap();
        let mut control = StopAfter(6);
        assert!(cursor
            .pull_family(&binding, &plan, &mut || false, &mut control)
            .is_none());
        assert_eq!(control.0, 0, "{family:?}");
        assert!(!cursor.family_slots[0].exhausted, "{family:?}");
        assert_eq!(cursor.state.index_snapshot(), before);
    }
}

#[test]
fn cancelled_pressure_open_does_not_reuse_partial_run_lengths() {
    use AssignmentMoveFamily::*;
    let (binding, mut plan) = fixture("pressure");
    let chunk = crate::phase::control::GENERATION_POLL_INTERVAL;
    plan.values = vec![Some(0); 4 * chunk];
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    for family in [Reassignment, OptionalRelease, OptionalTransfer] {
        // Transfer scans unassigned targets before pricing sources.
        let prior = if family == OptionalTransfer {
            plan.values.len().div_ceil(chunk) + 1
        } else {
            0
        };
        for cutoff in [prior + 2, prior + 6] {
            let state = ScalarAssignmentState::new(&binding, &plan);
            let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
                options, family, family, false, state,
            );
            let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
            let mut polls = 0;
            assert!(cursor
                .open_family_cursor(
                    &binding,
                    &plan,
                    family,
                    options,
                    &mut || {
                        polls += 1;
                        polls >= cutoff
                    },
                    &mut work
                )
                .is_none());
            assert_eq!(work.meter.pressure_keys, 1);
            assert!(work.meter.probes < 2 * plan.values.len() as u128);
            work.meter.probes = 0;
            assert!(cursor
                .open_family_cursor(&binding, &plan, family, options, &mut || false, &mut work)
                .is_some());
            assert_eq!(work.meter.probes, 2 * plan.values.len() as u128);
        }
    }
}

#[test]
fn cancelled_index_open_charges_only_visited_rows_and_rebuilds() {
    let (binding, mut plan) = fixture("index");
    let chunk = crate::phase::control::GENERATION_POLL_INTERVAL;
    plan.values = vec![Some(0); 4 * chunk + 1];
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    let family = AssignmentMoveFamily::ValueWindowSwap;
    let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
        options,
        family,
        family,
        false,
        ScalarAssignmentState::new(&binding, &plan),
    );
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    let mut polls = 0;
    assert!(cursor
        .open_family_cursor(
            &binding,
            &plan,
            family,
            options,
            &mut || {
                polls += 1;
                polls == 2
            },
            &mut work
        )
        .is_none());
    assert!(cursor.index_cache.is_none());
    assert_eq!(work.meter.index_rows, chunk as u128);
    assert!(cursor
        .open_family_cursor(&binding, &plan, family, options, &mut || false, &mut work)
        .is_some());
    assert_eq!(
        cursor.index_cache.as_ref().unwrap().sequence_keys.len(),
        plan.values.len()
    );
    assert_eq!(work.meter.index_rows, (chunk + plan.values.len()) as u128);
}

#[test]
fn sparse_value_scans_observe_cancellation_before_exhaustion() {
    use AssignmentMoveFamily::*;
    let (binding, mut plan) = fixture("sparse");
    plan.values = vec![Some(3); 2048];
    plan.values.extend([Some(0), Some(1), Some(2)]);
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    for family in [
        ValueWindowSwap,
        ValueLongWindowSwap,
        ValueWindowCycle,
        ValueRunRelease,
        ValueRunGapSwap,
    ] {
        let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
            options,
            family,
            family,
            false,
            ScalarAssignmentState::new(&binding, &plan),
        );
        let before = cursor.state.index_snapshot();
        cursor.value_index(&mut || false, &mut ()).unwrap();
        let mut control = StopAfter(6);
        assert!(cursor
            .pull_family(&binding, &plan, &mut || false, &mut control)
            .is_none());
        assert_eq!(control.0, 0);
        assert!(!cursor.family_slots[0].exhausted);
        assert_eq!(cursor.state.index_snapshot(), before);
    }
}

#[test]
fn compiled_stop_interrupts_a_sparse_block_scan_without_exhausting_it() {
    let (binding, mut plan) = fixture("sparse");
    plan.values = vec![Some(1); 256];
    plan.values[254..].fill(Some(0));
    let mut options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    options.max_depth = 2;
    let family = AssignmentMoveFamily::ValueBlockReassignment;
    let open = || {
        ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
            options,
            family,
            family,
            false,
            ScalarAssignmentState::new(&binding, &plan),
        )
    };
    for family in [
        AssignmentMoveFamily::Required,
        AssignmentMoveFamily::Reassignment,
    ] {
        let mut state = ScalarAssignmentState::new(&binding, &plan);
        state.guide_penalties = true;
        let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
            options, family, family, false, state,
        );
        let mut control = StopAfter(16);
        assert!(cursor
            .pull_family(&binding, &plan, &mut || false, &mut control)
            .is_none());
        assert_eq!(control.0, 0);
        assert!(!cursor.family_slots[0].exhausted);
    }
    let mut cursor = open();
    cursor.value_index(&mut || false, &mut ()).unwrap();
    let before = cursor.state.index_snapshot();
    let mut control = StopAfter(16);
    assert!(cursor
        .pull_family(&binding, &plan, &mut || false, &mut control)
        .is_none());
    assert_eq!(control.0, 0);
    assert!(!cursor.family_slots[0].exhausted);
    assert_eq!(cursor.yielded, 0);
    assert_eq!(cursor.state.index_snapshot(), before);
    let candidate = open()
        .pull_family(&binding, &plan, &mut || false, &mut ())
        .expect("a fresh step can still reach the last window");
    assert_eq!(candidate.edits().len(), 2);
    assert_eq!(candidate.edits()[0].entity_index, 254);
    assert_eq!(candidate.edits()[1].entity_index, 255);
}

#[test]
fn adaptive_family_order_preserves_unique_finite_edits() {
    let (binding, plan) = fixture("assignment");
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 5);
    let drain = |mut work: Ledger| {
        work.start_step();
        let mut cursor = ScalarAssignmentMoveCursor::new(&binding, &plan, options);
        let mut edits = FastSet::default();
        loop {
            let candidate = cursor.pull_family(&binding, &plan, &mut || false, &mut work);
            work.attempt(0, 0, candidate.is_some(), false);
            work.consume(0, Trial::Unscored);
            let Some(mov) = candidate else { return edits };
            assert!(edits.insert(normalized_move_key(&mov)));
        }
    };
    let ring = drain(Ledger::new(vec![vec![FAMILY_COUNT]], 1));
    for learn in [false, true] {
        let (_, work) = first_edits(&binding, &plan, true, learn);
        let policy = work.policies[1].as_ref().unwrap();
        assert_eq!(policy.shares().min() != policy.shares().max(), learn);
        assert_eq!(drain(work), ring);
    }
}

#[test]
fn duplicate_is_charged_once_to_its_proposing_slot() {
    use solverforge_core::fast_hash::FastMap;
    use Trial::{Reject, Retain};
    let (binding, plan) = fixture("shared");
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 5);
    // Independently enumerate each source before the stream deduplicates it.
    let mut sources = FastMap::<AssignmentMoveKey, Vec<usize>>::default();
    let mut raw = [0u64; FAMILY_COUNT];
    let mut isolated = ScalarAssignmentMoveCursor::new(&binding, &plan, options);
    for i in 0..isolated.family_slots.len() {
        let origin = isolated.family_slots[i].family as usize;
        while let Some(m) = isolated.next_slot_move(&binding, &plan, i, &mut || false, &mut ()) {
            raw[origin] += 1;
            let key = normalized_move_key(&m);
            sources.entry(key).or_default().push(origin);
        }
    }
    for adaptive in [false, true] {
        let mut cursor = ScalarAssignmentMoveCursor::new(&binding, &plan, options);
        let mut w = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        w.learn_family = adaptive;
        w.protect_effects = adaptive;
        let mut unique = [0u64; FAMILY_COUNT];
        let mut winner = None;
        loop {
            let start = w.report.consumed.len();
            let candidate = cursor.pull_family(&binding, &plan, &mut || false, &mut w);
            w.attempt(0, 0, candidate.is_some(), false);
            let Some(m) = candidate else {
                w.consume(0, Trial::Unscored);
                break;
            };
            // Retain the first shared edit through every later duplicate and failed pull.
            let ids = &sources[&normalized_move_key(&m)];
            let retain = winner.is_none() && ids.iter().any(|id| *id != ids[0]);
            w.trial(0, m.edits().len() as u128, true);
            w.consume(0, if retain { Retain(0) } else { Reject });
            let mut origins = w.report.consumed[start..]
                .iter()
                .filter(|e| e.1 != 0 && e.3);
            let lane = origins.next().unwrap().1 - 1;
            assert!(origins.next().is_none());
            assert!(ids.contains(&lane));
            if retain {
                winner = Some(lane);
            }
            unique[lane] += 1;
        }
        let winner = winner.expect("two distinct slots must propose the same edit");
        assert_eq!(unique.iter().sum::<u64>(), sources.len() as u64);
        assert!(w.report.nodes[0][1..].iter().any(|c| c.duplicate > 0));
        w.commit(0, None, |_, _, c| c.direct_gain += 4);
        for (i, c) in w.report.nodes[0][1..].iter().enumerate() {
            assert_eq!(c.evaluated, unique[i]);
            assert_eq!(c.work.scores, u128::from(unique[i]));
            assert_eq!(c.work.undos, c.work.scores);
            assert_eq!(c.committed, u64::from(i == winner));
            assert_eq!(c.direct_gain, 4 * u128::from(i == winner));
            assert_eq!(c.duplicate, raw[i] - unique[i], "family {i}");
            assert_eq!(c.attempts, raw[i] + 1);
            assert_eq!(c.failed, 1);
        }
    }
}

#[test]
fn same_family_two_groups_independent() {
    let mut w = Ledger::new(vec![vec![FAMILY_COUNT, FAMILY_COUNT]], 1);
    w.learn_family = true;
    w.protect_effects = true;
    let mut smooth = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    smooth.learn_family = true;
    smooth.protect_effects = true;
    for epoch in 0..2 {
        let mut counts = [[0; FAMILY_COUNT]; 2];
        let mut fixed = [0; FAMILY_COUNT];
        for step in 0..(FAMILY_COUNT * 128) {
            w.start_step();
            smooth.start_step();
            let control = smooth.choose_family(5).unwrap();
            fixed[control] += 1;
            smooth.family(control, true, false, smooth.meter);
            smooth.attempt(0, 0, true, false);
            smooth.consume(0, Trial::Reject);
            for (group, turns) in counts.iter_mut().enumerate() {
                w.leaf = group;
                let lane = w.choose_family(5).unwrap();
                if epoch == 0 && step < FAMILY_COUNT * 8 {
                    assert_eq!(lane, control);
                }
                turns[lane] += 1;
                w.family(lane, true, false, w.meter);
                w.attempt(0, group, true, false);
                w.consume(0, Trial::Retain(step));
                w.commit(step, None, |_, _, row| {
                    if lane == (group ^ epoch) {
                        row.direct_gain += 4
                    }
                });
            }
            for policy in w.policies.iter_mut().flatten() {
                policy.finish();
            }
        }
        assert_eq!(fixed, [128; FAMILY_COUNT]);
        for (group, turns) in counts.iter().enumerate() {
            assert!(turns.iter().all(|n| *n > 0));
            let winner = group ^ epoch;
            assert!(turns[winner] > fixed[winner]);
            assert!(turns[winner] > turns[winner ^ 1]);
        }
    }
}
#[test]
fn construction_ignores_search_weights() {
    let (binding, plan) = fixture("construction");
    let required = || {
        let mut cursor = ScalarAssignmentMoveCursor::required(
            &binding,
            &plan,
            ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new()),
            vec![true; plan.values.len()],
        );
        let mut keys = Vec::new();
        while let Some(m) = cursor.next_move_with_control(&binding, &plan, &mut || false) {
            keys.push(normalized_move_key(&m));
        }
        keys
    };
    let before = required();
    assert!(!before.is_empty());
    let (ring, _) = first_edits(&binding, &plan, false, false);
    let (smooth, _) = first_edits(&binding, &plan, true, false);
    let (learned, _) = first_edits(&binding, &plan, true, true);
    assert_ne!(ring, smooth);
    assert_ne!(smooth, learned);
    assert_ne!(ring, learned);
    assert_eq!(before, required());
}

// Keep the solution and the tie order fixed. Only the learned arm applies
// window updates; the smooth control retains the same debts and base shares.
fn first_edits(
    binding: &ScalarAssignmentBinding<Plan>,
    plan: &Plan,
    smooth: bool,
    learn: bool,
) -> (Vec<AssignmentMoveKey>, Ledger) {
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 1, 5);
    let mut state = ScalarAssignmentState::new(binding, plan);
    let mut w = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    w.protect_effects = smooth;
    w.learn_family = smooth;
    let mut edits = Vec::new();
    let mut updates = 0;
    for i in 0..512 {
        w.start_step();
        let mut cursor = ScalarAssignmentMoveCursor::with_pooled_state(options, state);
        let m = cursor
            .pull_family(binding, plan, &mut || false, &mut w)
            .unwrap();
        let key = normalized_move_key(&m);
        let gain = if edits.first().is_none_or(|first| first == &key) {
            4
        } else {
            0
        };
        edits.push(key);
        w.attempt(0, 0, true, false);
        w.trial(0, m.edits().len() as u128, true);
        w.consume(0, Trial::Retain(i));
        w.commit(i, None, |_, _, c| c.direct_gain += gain);
        if learn && w.policies[1].as_mut().unwrap().finish() {
            updates += 1;
        }
        state = cursor.into_state();
    }
    if learn {
        assert!(updates > 1);
    }
    (edits, w)
}
