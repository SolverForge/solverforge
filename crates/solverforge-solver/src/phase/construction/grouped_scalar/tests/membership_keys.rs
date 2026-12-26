use super::super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::super::assignment_value_index::assigned_value_sequence_index;
use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarGroupLimits, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::ScalarGroup;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone)]
struct Plan {
    values: Vec<Option<usize>>,
    key_epoch: usize,
    sequence_reads: &'static AtomicUsize,
    capacity_reads: &'static AtomicUsize,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        None
    }
    fn set_score(&mut self, _: Option<SoftScore>) {}
}

thread_local! {
    static VALUE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn binding() -> ScalarAssignmentBinding<Plan> {
    binding_with_sequence(|plan, entity, _| {
        plan.sequence_reads.fetch_add(1, Ordering::Relaxed);
        Some(entity % 5 + plan.key_epoch)
    })
}

fn binding_with_sequence(
    sequence: fn(&Plan, usize, usize) -> Option<usize>,
) -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| {
            VALUE_READS.with(|n| n.set(n.get() + 1));
            plan.values[entity]
        },
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2],
        },
        true,
    );
    let mut groups = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "membership",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_required_entity(|plan: &Plan, entity| plan.key_epoch % 2 == 1 && entity % 3 == 0)
        .with_capacity_key(|plan: &Plan, entity, value| {
            plan.capacity_reads.fetch_add(1, Ordering::Relaxed);
            Some(plan.key_epoch * 1000 + (entity % 3) * 3 + value)
        })
        .with_sequence_key(sequence)],
        &[slot],
    );
    let ScalarGroupBindingKind::Assignment(binding) = groups.remove(0).kind else {
        panic!("expected assignment binding");
    };
    binding
}

#[test]
fn sparse_membership_refresh_matches_rebuild_through_batches_and_global_key_changes() {
    static SEQUENCE_READS: AtomicUsize = AtomicUsize::new(0);
    static CAPACITY_READS: AtomicUsize = AtomicUsize::new(0);
    let group = binding();
    let mut plan = Plan {
        values: vec![None; 31],
        key_epoch: 0,
        sequence_reads: &SEQUENCE_READS,
        capacity_reads: &CAPACITY_READS,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut placed = ScalarAssignmentState::new(&group, &plan);
    let mut seed = 7_u64;
    for step in 0..400 {
        if step % 29 == 0 {
            plan.key_epoch += 1;
        }
        let mut rows = Vec::new();
        for entity in 0..plan.values.len() {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            if seed.is_multiple_of(7) || step % 29 == 0 {
                let value = (seed >> 32) % 4;
                plan.values[entity] = (value < 3).then_some(value as usize);
                rows.push((entity, plan.values[entity]));
            }
        }
        let assigned_updates = rows.iter().filter(|(_, value)| value.is_some()).count();
        SEQUENCE_READS.store(0, Ordering::Relaxed);
        CAPACITY_READS.store(0, Ordering::Relaxed);
        state.refresh_rows(&group, &plan, rows, false);
        assert_eq!(SEQUENCE_READS.load(Ordering::Relaxed), assigned_updates);
        assert_eq!(CAPACITY_READS.load(Ordering::Relaxed), assigned_updates);
        let rebuilt = ScalarAssignmentState::new(&group, &plan);
        assert_eq!(
            state.index_snapshot(),
            rebuilt.index_snapshot(),
            "step {step}"
        );
        assert_eq!(state.values, rebuilt.values);
        assert_eq!(state.required, rebuilt.required);
        assert_eq!(state.capacity_keys, rebuilt.capacity_keys);
        assert_eq!(state.sequence_keys, rebuilt.sequence_keys);
        // Construction sees only genuine edits, even when every key changed.
        let edits = plan
            .values
            .iter()
            .copied()
            .enumerate()
            .filter(|&(i, v)| placed.values[i] != v)
            .collect::<Vec<_>>();
        let new_obligation = rebuilt
            .required
            .iter()
            .enumerate()
            .any(|(i, &required)| required && !placed.required[i] && plan.values[i].is_none());
        let expected =
            ScalarAssignmentState::retaining_required(&group, &plan, placed.required.clone());
        assert_eq!(
            placed.refresh_placement(&group, &plan, &edits),
            new_obligation
        );
        assert_eq!(placed.required, expected.required);
        assert_eq!(placed.index_snapshot(), expected.index_snapshot());
        assert_eq!(placed.values, expected.values);
        // Independent scan: count occupied positions, not rows. Duplicate
        // occupants, holes and batches that split and join runs are intentional.
        let mut expected = (0..plan.values.len())
            .filter(|&i| plan.values[i].is_some())
            .collect::<Vec<_>>();
        expected.sort_by_key(|&i| {
            let value = plan.values[i];
            let occupied = |pos| {
                plan.values
                    .iter()
                    .enumerate()
                    .any(|(j, &v)| v == value && j % 5 == pos)
            };
            let length = 1
                + (0..i % 5).rev().take_while(|&pos| occupied(pos)).count()
                + (i % 5 + 1..5).take_while(|&pos| occupied(pos)).count();
            let count = plan.values.iter().filter(|&&v| v == value).count();
            (std::cmp::Reverse(length), std::cmp::Reverse(count), i)
        });
        assert_eq!(
            state
                .assigned_by_pressure(&group, &plan, false, &mut (), &mut || false)
                .unwrap(),
            expected,
            "step {step}"
        );
    }
}

#[test]
fn value_index_uses_recorded_membership_keys_without_reinvoking_callbacks() {
    static SEQUENCE_READS: AtomicUsize = AtomicUsize::new(0);
    static CAPACITY_READS: AtomicUsize = AtomicUsize::new(0);
    let group = binding();
    let plan = Plan {
        values: vec![Some(2), None, Some(0)],
        key_epoch: 0,
        sequence_reads: &SEQUENCE_READS,
        capacity_reads: &CAPACITY_READS,
    };
    let state = ScalarAssignmentState::new(&group, &plan);
    SEQUENCE_READS.store(0, Ordering::Relaxed);
    CAPACITY_READS.store(0, Ordering::Relaxed);
    let index = assigned_value_sequence_index(
        &state,
        ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new()),
    );
    assert_eq!(index.values, vec![0, 2]);
    assert_eq!(index.sequence_keys, vec![0, 2]);
    assert_eq!(state.sequence_members(2, 0), &[0]);
    assert_eq!(state.sequence_members(0, 2), &[2]);
    assert_eq!(
        SEQUENCE_READS.load(Ordering::Relaxed),
        0,
        "the base already owns the membership keys"
    );
    assert_eq!(CAPACITY_READS.load(Ordering::Relaxed), 0);
}

/// The LS step loop drops its cursor after each committed step. The grouped
/// pool must (a) hand the maintained base back to the solve-owned slot,
/// (b) reuse it without callback-driven rebuild when nothing moved, and
/// (c) refresh only the changed rows when a commit moved values.
#[test]
fn grouped_assignment_pool_refreshes_only_changed_rows_between_steps() {
    static SEQUENCE_READS: AtomicUsize = AtomicUsize::new(0);
    static CAPACITY_READS: AtomicUsize = AtomicUsize::new(0);
    let group = binding();
    let mut plan = Plan {
        values: vec![None, None, Some(2), None],
        key_epoch: 0,
        sequence_reads: &SEQUENCE_READS,
        capacity_reads: &CAPACITY_READS,
    };
    let mut pool = Some(ScalarAssignmentState::new(&group, &plan));

    // Step 2: one committed change moved row 0 to Some(0). Maintenance must
    // see the diff, refresh exactly that row, and match a fresh rebuild.
    plan.values = vec![Some(0), None, Some(2), None];
    {
        let state = pool.as_mut().expect("pool live between steps");
        let changed = (0..state.row_count())
            .filter(|&entity| state.current_value(entity) != group.current_value(&plan, entity))
            .collect::<Vec<_>>();
        assert_eq!(changed, vec![0]);
        SEQUENCE_READS.store(0, Ordering::Relaxed);
        CAPACITY_READS.store(0, Ordering::Relaxed);
        state.refresh_rows(
            &group,
            &plan,
            changed
                .into_iter()
                .map(|entity| (entity, group.current_value(&plan, entity))),
            false,
        );
        assert_eq!(
            CAPACITY_READS.load(Ordering::Relaxed),
            1,
            "one moved row re-derives its keys once"
        );
        let rebuilt = ScalarAssignmentState::new(&group, &plan);
        assert_eq!(state.index_snapshot(), rebuilt.index_snapshot());
    }

    // Step 3 with no committed change: zero key callbacks.
    SEQUENCE_READS.store(0, Ordering::Relaxed);
    CAPACITY_READS.store(0, Ordering::Relaxed);
    {
        let state = pool.as_ref().expect("pool live between steps");
        assert!((0..state.row_count())
            .all(|entity| state.current_value(entity) == group.current_value(&plan, entity)));
    }
    assert_eq!(CAPACITY_READS.load(Ordering::Relaxed), 0);
    assert_eq!(SEQUENCE_READS.load(Ordering::Relaxed), 0);
}

#[test]
fn overlay_retracts_recorded_capacity_membership_and_leaves_base_unchanged() {
    static SEQUENCE_READS: AtomicUsize = AtomicUsize::new(0);
    static CAPACITY_READS: AtomicUsize = AtomicUsize::new(0);
    let group = binding();
    let plan = Plan {
        values: vec![Some(2), None, Some(0)],
        key_epoch: 0,
        sequence_reads: &SEQUENCE_READS,
        capacity_reads: &CAPACITY_READS,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    CAPACITY_READS.store(0, Ordering::Relaxed);
    assert!(state.assignment_feasible_after_edits(&group, &plan, &[(0, None), (1, Some(1))]));
    assert_eq!(
        CAPACITY_READS.load(Ordering::Relaxed),
        1,
        "only arrivals evaluate a new capacity key"
    );
    assert_eq!(state.index_snapshot(), before);
    assert_eq!(state.capacity_keys, vec![Some(2), None, Some(6)]);
    assert_eq!(state.sequence_keys, vec![Some(0), None, Some(2)]);
}
#[test]
fn rollback_does_not_grow_touch_history() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let plan = Plan {
        values: vec![Some(0), Some(1)],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let state = ScalarAssignmentState::new(&binding(), &plan);
    let mut overlay = AssignmentPathOverlay::default();
    let root = overlay.checkpoint();
    overlay.set_value(&state, 0, Some(2));
    for _ in 0..64 {
        let inner = overlay.checkpoint();
        for value in 0..64 {
            overlay.set_value(&state, 0, Some(value % 3));
            overlay.set_value(&state, 1, None);
        }
        assert_eq!(overlay.touch_count(), 3);
        overlay.rollback(inner);
        assert_eq!(overlay.current_value(&state, 0), Some(2));
        assert_eq!(overlay.current_value(&state, 1), Some(1));
    }
    overlay.rollback(root);
    assert_eq!(overlay.touch_count(), 0);
    assert_eq!(overlay.current_value(&state, 0), Some(0));
}
#[test]
fn placement_rekeys_untouched_rows_after_shadow_change() {
    use super::super::assignment_stream::{ResumeScratch, ScalarAssignmentMoveCursor};
    static READS: AtomicUsize = AtomicUsize::new(0);
    let mut plan = Plan {
        values: vec![Some(0), Some(1), None, None],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let group = binding();
    let options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    let mut cursor = ScalarAssignmentMoveCursor::required(&group, &plan, options, Vec::new());
    plan.values[2] = Some(2);
    plan.key_epoch = 1;
    VALUE_READS.with(|n| n.set(0));
    assert!(cursor.resume_after_placement(&group, &plan, &[2], 2, &mut ResumeScratch::default()));
    assert_eq!(VALUE_READS.with(std::cell::Cell::get), 1);
    let state = cursor.into_state();
    let fresh = ScalarAssignmentState::new(&group, &plan);
    assert_eq!(state.index_snapshot(), fresh.index_snapshot());
    assert_eq!(state.required, fresh.required);
}
#[test]
fn run_pressure_only_revisits_split_and_joined_runs() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let mut plan = Plan {
        values: vec![Some(0); 256],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let group =
        binding_with_sequence(|_, i, _| Some(if i < 128 { i } else { usize::MAX - i + 128 }));
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut work = crate::stats::choice::Ledger::new(vec![vec![0]], 1);
    let rank = |s: &mut ScalarAssignmentState, p: &Plan, w: &mut crate::stats::choice::Ledger| {
        s.assigned_by_pressure(&group, p, false, w, &mut || false)
            .unwrap()
    };
    let rows = rank(&mut state, &plan, &mut work);
    assert_eq!(rows, (0..256).collect::<Vec<_>>());
    assert!(work.meter.probes <= 3 * 256, "{} probes", work.meter.probes);
    for value in [None, Some(0), Some(1), Some(0)] {
        plan.values[30] = value;
        state.refresh_rows(&group, &plan, [(30, value)], false);
        work.meter.probes = 0;
        let rows = rank(&mut state, &plan, &mut work);
        assert_eq!(rows[0], if value == Some(0) { 0 } else { 128 });
        assert!(work.meter.probes <= 260);
        work.meter.probes = 0;
        assert_eq!(rank(&mut state, &plan, &mut work), rows);
        assert_eq!(work.meter.probes, 0);
    }
}
#[test]
fn exhaustive_membership_trial_undo_and_commit() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let group = binding();
    let domain = [None, Some(0), Some(1), Some(2)];
    for mask in 0..256 {
        let mut plan = Plan {
            values: (0..4).map(|i| domain[(mask >> (2 * i)) & 3]).collect(),
            key_epoch: 0,
            sequence_reads: &READS,
            capacity_reads: &READS,
        };
        let mut state = ScalarAssignmentState::new(&group, &plan);
        let before = state.index_snapshot();
        for a in 0..4 {
            for b in a + 1..4 {
                for x in domain {
                    for y in domain {
                        let old = [(a, plan.values[a]), (b, plan.values[b])];
                        let edits = [(a, x), (b, y)];
                        let mut overlay = AssignmentPathOverlay::default();
                        let root = overlay.checkpoint();
                        for (row, v) in edits {
                            overlay.set_value(&state, row, v);
                            plan.values[row] = v;
                        }
                        for (i, &v) in plan.values.iter().enumerate() {
                            assert_eq!(overlay.current_value(&state, i), v);
                        }
                        overlay.rollback(root);
                        for (row, v) in old {
                            assert_eq!(overlay.current_value(&state, row), v);
                        }
                        assert_eq!(state.index_snapshot(), before);
                        state.refresh_rows(&group, &plan, edits, false);
                        for (i, v) in plan.values.iter().enumerate() {
                            if let Some(value) = v {
                                let rows = (0..4)
                                    .filter(|&j| j % 3 == i % 3 && plan.values[j] == *v)
                                    .collect::<Vec<_>>();
                                assert_eq!(state.capacity_occupants(i % 3 * 3 + value), rows);
                                assert_eq!(state.sequence_members(*value, i), [i]);
                            }
                        }
                        for (row, v) in old {
                            plan.values[row] = v;
                        }
                        state.refresh_rows(&group, &plan, old, false);
                        assert_eq!(state.index_snapshot(), before);
                    }
                }
            }
        }
    }
}
#[test]
fn sparse_refresh_is_independent_of_horizon_and_rule_density() {
    static KEYS: AtomicUsize = AtomicUsize::new(0);
    static EDGES: AtomicUsize = AtomicUsize::new(0);
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.values.len(),
        "value",
        |p, i, _| p.values[i],
        |p, i, _, v| p.values[i] = v,
        ValueSource::CountableRange { from: 0, to: 3 },
        true,
    );
    let declaration =
        ScalarGroup::assignment("sparse", ScalarTarget::from_descriptor_index(0, "value"))
            .with_sequence_key(|p: &Plan, i, _| {
                p.sequence_reads.fetch_add(1, Ordering::Relaxed);
                let horizon = p.key_epoch / 512;
                Some(
                    horizon
                        + if i == 0 {
                            0
                        } else if i <= p.key_epoch % 512 {
                            1
                        } else {
                            4
                        },
                )
            })
            .with_assignment_rule(|p: &Plan, left, _, right, _| {
                p.capacity_reads.fetch_add(1, Ordering::Relaxed);
                assert_eq!(left, 0);
                assert!(right <= p.key_epoch % 512);
                true
            });
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    for horizon in [0, 100, 1_000_000] {
        for density in [0, 1, 16, 128] {
            let mut plan = Plan {
                values: vec![Some(1); 257],
                key_epoch: horizon * 512 + density,
                sequence_reads: &KEYS,
                capacity_reads: &EDGES,
            };
            plan.values[0] = None;
            let mut state = ScalarAssignmentState::new(&group, &plan);
            EDGES.store(0, Ordering::Relaxed);
            assert!(state.assignment_feasible_after_edits(&group, &plan, &[(0, Some(1))]));
            assert_eq!(EDGES.load(Ordering::Relaxed), density);
            // Every peer is still checked, but all those pairs share a boundary.
            assert!(state.overlay.rule_scratch_len() <= 1);
            EDGES.store(0, Ordering::Relaxed);
            // A second edit touches the same boundary from the opposite side.
            if density > 0 {
                assert!(state.assignment_feasible_after_edits(
                    &group,
                    &plan,
                    &[(1, Some(1)), (0, Some(1))],
                ));
                assert_eq!(EDGES.load(Ordering::Relaxed), density);
                assert_eq!(state.overlay.rule_scratch_len(), 1);
            }
            plan.values[0] = Some(1);
            KEYS.store(0, Ordering::Relaxed);
            state.refresh_rows(&group, &plan, [(0, Some(1))], false);
            assert_eq!(KEYS.load(Ordering::Relaxed), 1);
            assert_eq!(
                state.index_snapshot(),
                ScalarAssignmentState::new(&group, &plan).index_snapshot()
            );
        }
    }
}
