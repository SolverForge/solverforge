/* The path overlay's arrival indexes against an exact oracle, and the
required batch's hook work against the size of the batch.

The oracle keeps its own map of pending values, mirrors every recorded value
and rollback, and derives blockers by scanning every entity: capacity
blockers are the entities whose current value has the requested capacity key,
and rule blockers are the current members of the neighbouring sequences when
the rule rejects the assignment. */

use std::cell::Cell;
use std::collections::HashMap;

use super::super::assignment_path_overlay::AssignmentPathOverlay;
use super::super::assignment_required_batch::required_batch_move;
use super::*;

const ENTITIES: usize = 24;
const VALUES: usize = 6;

fn mixed_capacity(_: &AssignmentPlan, entity: usize, value: usize) -> Option<usize> {
    if (entity + value).is_multiple_of(7) {
        None
    } else {
        Some(value * 2 + entity % 2)
    }
}

fn mixed_sequence(_: &AssignmentPlan, entity: usize, value: usize) -> Option<usize> {
    if entity % 11 == 10 {
        None
    } else {
        Some((entity + value) % 6)
    }
}

fn mixed_rule(_: &AssignmentPlan, left: usize, value: usize, right: usize, _: usize) -> bool {
    !(left * 7 + right * 3 + value).is_multiple_of(5)
}

fn binding_with(
    capacity: fn(&AssignmentPlan, usize, usize) -> Option<usize>,
    sequence: fn(&AssignmentPlan, usize, usize) -> Option<usize>,
    rule: fn(&AssignmentPlan, usize, usize, usize, usize) -> bool,
) -> ScalarAssignmentBinding<AssignmentPlan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Task",
        entity_count,
        "worker",
        current_value,
        set_value,
        ValueSource::EntitySlice {
            values_for_entity: candidates,
        },
        true,
    )
    .with_candidate_values(candidates);
    let groups = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "indexed_overlay",
            ScalarTarget::from_descriptor_index(0, "worker"),
        )
        .with_required_entity(required)
        .with_capacity_key(capacity)
        .with_sequence_key(sequence)
        .with_assignment_rule(rule)],
        &[slot],
    );
    match groups.into_iter().next().unwrap().kind {
        ScalarGroupBindingKind::Assignment(binding) => binding,
        _ => panic!("expected assignment group"),
    }
}

struct Oracle {
    pending: HashMap<usize, Option<usize>>,
    journal: Vec<(usize, Option<Option<usize>>)>,
}

impl Oracle {
    fn current(&self, state: &ScalarAssignmentState, entity: usize) -> Option<usize> {
        self.pending
            .get(&entity)
            .copied()
            .unwrap_or_else(|| state.current_value(entity))
    }

    fn set(&mut self, state: &ScalarAssignmentState, entity: usize, value: Option<usize>) {
        if self.current(state, entity) == value {
            return;
        }
        let previous = self.pending.insert(entity, value);
        self.journal.push((entity, previous));
    }

    fn rollback(&mut self, checkpoint: usize) {
        while self.journal.len() > checkpoint {
            let (entity, previous) = self.journal.pop().unwrap();
            match previous {
                Some(value) => self.pending.insert(entity, value),
                None => self.pending.remove(&entity),
            };
        }
    }

    fn members(
        &self,
        state: &ScalarAssignmentState,
        plan: &AssignmentPlan,
        value: usize,
        sequence: usize,
    ) -> Vec<usize> {
        (0..ENTITIES)
            .filter(|entity| {
                self.current(state, *entity) == Some(value)
                    && mixed_sequence(plan, *entity, value) == Some(sequence)
            })
            .collect()
    }

    fn blockers(
        &self,
        state: &ScalarAssignmentState,
        plan: &AssignmentPlan,
        entity: usize,
        value: usize,
    ) -> (Vec<usize>, Option<bool>) {
        let mut blockers = Vec::new();
        if let Some(key) = mixed_capacity(plan, entity, value) {
            blockers.extend((0..ENTITIES).filter(|other| {
                *other != entity
                    && self
                        .current(state, *other)
                        .is_some_and(|current| mixed_capacity(plan, *other, current) == Some(key))
            }));
        }
        let verdict = match mixed_sequence(plan, entity, value) {
            None => true,
            Some(sequence) => {
                let left = sequence.checked_sub(1).map_or_else(Vec::new, |previous| {
                    self.members(state, plan, value, previous)
                });
                let right = self.members(state, plan, value, sequence + 1);
                let allowed = left
                    .iter()
                    .all(|l| *l == entity || mixed_rule(plan, *l, value, entity, value))
                    && right
                        .iter()
                        .all(|r| *r == entity || mixed_rule(plan, entity, value, *r, value));
                if !allowed {
                    blockers.extend(left.into_iter().chain(right).filter(|m| *m != entity));
                }
                allowed
            }
        };
        blockers.sort_unstable();
        blockers.dedup();
        (blockers, Some(verdict))
    }
}

struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % bound
    }
}

#[test]
fn indexed_overlay_blockers_match_full_scan_oracle_across_rollbacks() {
    let binding = binding_with(mixed_capacity, mixed_sequence, mixed_rule);
    for seed in 0..64u64 {
        let mut rng = Lcg(seed);
        let plan = AssignmentPlan {
            score: None,
            assignments: (0..ENTITIES)
                .map(|_| match rng.below(VALUES + 2) {
                    value if value < VALUES => Some(value),
                    _ => None,
                })
                .collect(),
            candidates: vec![(0..VALUES).collect(); ENTITIES],
        };
        let state = ScalarAssignmentState::new(&binding, &plan);
        let mut overlay = AssignmentPathOverlay::default();
        let mut oracle = Oracle {
            pending: HashMap::new(),
            journal: Vec::new(),
        };
        let mut checkpoints = Vec::new();
        let mut blockers = Vec::new();
        for step in 0..400 {
            match rng.below(10) {
                0..=4 => {
                    let entity = rng.below(ENTITIES);
                    let value = match rng.below(VALUES + 1) {
                        value if value < VALUES => Some(value),
                        _ => None,
                    };
                    overlay.set_value(&state, &binding, &plan, entity, value);
                    oracle.set(&state, entity, value);
                }
                5 | 6 => {
                    assert_eq!(overlay.checkpoint(), oracle.journal.len());
                    checkpoints.push(overlay.checkpoint());
                }
                7 | 8 => {
                    if let Some(checkpoint) = checkpoints.pop() {
                        overlay.rollback(&binding, &plan, checkpoint);
                        oracle.rollback(checkpoint);
                    }
                }
                _ => {
                    if rng.below(4) == 0 {
                        overlay.clear();
                        oracle.pending.clear();
                        oracle.journal.clear();
                        checkpoints.clear();
                    }
                }
            }
            for entity in 0..ENTITIES {
                assert_eq!(
                    overlay.current_value(&state, entity),
                    oracle.current(&state, entity),
                    "seed {seed} step {step} entity {entity}"
                );
            }
            let entity = rng.below(ENTITIES);
            let value = rng.below(VALUES);
            let verdict = overlay.blockers(&state, &binding, &plan, entity, value, &mut blockers);
            let (expected, expected_verdict) = oracle.blockers(&state, &plan, entity, value);
            assert_eq!(
                (blockers.clone(), verdict),
                (expected, expected_verdict),
                "seed {seed} step {step} entity {entity} value {value}"
            );
        }
    }
}

thread_local! {
    static KEY_HOOK_CALLS: Cell<usize> = const { Cell::new(0) };
}

fn count_key_hook() {
    KEY_HOOK_CALLS.with(|calls| calls.set(calls.get() + 1));
}

fn counted_capacity(_: &AssignmentPlan, _: usize, value: usize) -> Option<usize> {
    count_key_hook();
    Some(value)
}

fn counted_sequence(_: &AssignmentPlan, entity: usize, _: usize) -> Option<usize> {
    count_key_hook();
    Some(entity)
}

fn allows_every_edge(_: &AssignmentPlan, _: usize, _: usize, _: usize, _: usize) -> bool {
    true
}

#[test]
fn required_batch_key_work_grows_linearly_with_required_rows() {
    let binding = binding_with(counted_capacity, counted_sequence, allows_every_edge);
    let calls_for = |rows: usize| {
        let plan = AssignmentPlan {
            score: None,
            assignments: vec![None; rows],
            candidates: (0..rows).map(|entity| vec![entity]).collect(),
        };
        let mut state = ScalarAssignmentState::new(&binding, &plan);
        KEY_HOOK_CALLS.with(|calls| calls.set(0));
        let batch = required_batch_move(
            &binding,
            &plan,
            &mut state,
            ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new()),
            &mut || false,
        )
        .expect("every required row has a free value");
        assert_eq!(batch.edits().len(), rows);
        KEY_HOOK_CALLS.with(Cell::get)
    };
    let small = calls_for(256);
    let large = calls_for(1024);
    assert!(
        large <= small * 5,
        "key hook calls grew from {small} at 256 rows to {large} at 1024 rows"
    );
}
