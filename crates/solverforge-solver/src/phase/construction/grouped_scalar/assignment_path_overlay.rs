use solverforge_core::fast_hash::FastMap;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::ScalarAssignmentBinding;

const NO_ENTITY: u32 = u32::MAX;
const UNASSIGNED: usize = usize::MAX;

/* Pending assignments of one discovery. Every pending assigned row is linked
into the chain of its capacity key and the chain of its (value, sequence)
coordinate, so blocker and rule-member queries walk the rows of one key
instead of every pending row. The required batch keeps one pending row per
placed required entity, so a scan of all pending rows per query made the
batch quadratic in the required rows. Chains are intrusive: a row's links
live in its pending entry, and the head maps, allocated on the first link,
hold one row per key. */
#[derive(Default)]
pub(super) struct AssignmentPathOverlay {
    changed: FastMap<usize, PendingValue>,
    journal: Vec<(usize, Option<Option<usize>>)>,
    chains: Option<Box<ChainHeads>>,
}

#[derive(Default)]
struct ChainHeads {
    capacity: FastMap<usize, u32>,
    sequence: FastMap<(usize, usize), u32>,
}

/* `value` is the pending value index, or `UNASSIGNED` for a pending
unassignment; value indexes never reach `usize::MAX`. Links are row indexes
below `u32::MAX`, which keeps a pending entry as small as the bare value. */
struct PendingValue {
    value: usize,
    capacity_next: u32,
    sequence_next: u32,
}

impl PendingValue {
    fn value(&self) -> Option<usize> {
        (self.value != UNASSIGNED).then_some(self.value)
    }
}

impl AssignmentPathOverlay {
    pub(super) fn clear(&mut self) {
        self.changed.clear();
        self.journal.clear();
        if let Some(chains) = &mut self.chains {
            if !chains.capacity.is_empty() {
                chains.capacity.clear();
            }
            if !chains.sequence.is_empty() {
                chains.sequence.clear();
            }
        }
    }

    /// Sizes the pending rows and their key chains for `rows` more pending
    /// assignments, so a discovery of known size grows each table once.
    pub(super) fn reserve(&mut self, rows: usize) {
        self.changed.reserve(rows);
        self.journal.reserve(rows);
        let chains = self.chains.get_or_insert_with(Box::default);
        chains.capacity.reserve(rows);
        chains.sequence.reserve(rows);
    }

    pub(super) fn checkpoint(&self) -> usize {
        self.journal.len()
    }

    pub(super) fn current_value(
        &self,
        state: &ScalarAssignmentState,
        entity: usize,
    ) -> Option<usize> {
        self.changed
            .get(&entity)
            .map_or_else(|| state.current_value(entity), PendingValue::value)
    }

    pub(super) fn set_value<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: Option<usize>,
    ) {
        if self.current_value(state, entity) == value {
            return;
        }
        let previous = self.changed.get(&entity).map(PendingValue::value);
        self.replace(group, solution, entity, previous.flatten(), Some(value));
        self.journal.push((entity, previous));
    }

    pub(super) fn rollback<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        checkpoint: usize,
    ) {
        while self.journal.len() > checkpoint {
            let (entity, previous) = self.journal.pop().expect("journal length was checked");
            let current = self.changed.get(&entity).and_then(PendingValue::value);
            self.replace(group, solution, entity, current, previous);
        }
    }

    /* Moves `entity` from the chains of its pending value `from` to those of
    `to`; `to == None` drops the pending row so the base value shows again. */
    fn replace<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        from: Option<usize>,
        to: Option<Option<usize>>,
    ) {
        if let Some(value) = from {
            self.unlink(group, solution, entity, value);
        }
        let Some(value) = to else {
            self.changed.remove(&entity);
            return;
        };
        debug_assert_ne!(
            value,
            Some(UNASSIGNED),
            "value indexes stay below usize::MAX"
        );
        let pending = PendingValue {
            value: value.unwrap_or(UNASSIGNED),
            capacity_next: NO_ENTITY,
            sequence_next: NO_ENTITY,
        };
        self.changed.insert(entity, pending);
        if let Some(value) = value {
            self.link(group, solution, entity, value);
        }
    }

    fn link<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
    ) {
        let capacity_key = group.capacity_key(solution, entity, value);
        let sequence_key = group.sequence_key(solution, entity, value);
        if capacity_key.is_none() && sequence_key.is_none() {
            return;
        }
        let row = link_row(entity);
        let chains = self.chains.get_or_insert_with(Box::default);
        let capacity_next = capacity_key.map_or(NO_ENTITY, |key| {
            chains.capacity.insert(key, row).unwrap_or(NO_ENTITY)
        });
        let sequence_next = sequence_key.map_or(NO_ENTITY, |sequence| {
            chains
                .sequence
                .insert((value, sequence), row)
                .unwrap_or(NO_ENTITY)
        });
        let pending = self
            .changed
            .get_mut(&entity)
            .expect("a linked row has a pending value");
        pending.capacity_next = capacity_next;
        pending.sequence_next = sequence_next;
    }

    fn unlink<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
    ) {
        let capacity_key = group.capacity_key(solution, entity, value);
        let sequence_key = group.sequence_key(solution, entity, value);
        if capacity_key.is_none() && sequence_key.is_none() {
            return;
        }
        let chains = self
            .chains
            .as_deref_mut()
            .expect("a linked row has chain heads");
        if let Some(key) = capacity_key {
            unlink_from_chain(
                &mut self.changed,
                &mut chains.capacity,
                key,
                entity,
                |pending| &mut pending.capacity_next,
            );
        }
        if let Some(sequence) = sequence_key {
            unlink_from_chain(
                &mut self.changed,
                &mut chains.sequence,
                (value, sequence),
                entity,
                |pending| &mut pending.sequence_next,
            );
        }
    }

    fn capacity_chain(&self, key: usize) -> impl Iterator<Item = usize> + '_ {
        let head = self
            .chains
            .as_deref()
            .and_then(|chains| chains.capacity.get(&key).copied());
        chain(&self.changed, head, |pending| pending.capacity_next)
    }

    /* Rows whose current value is `value` at `sequence`: recorded members the
    overlay leaves on `value`, then pending arrivals not recorded there. */
    fn members<'a>(
        &'a self,
        state: &'a ScalarAssignmentState,
        value: usize,
        sequence: usize,
    ) -> impl Iterator<Item = usize> + 'a {
        let recorded = state.sequence_members(value, sequence);
        let head = self
            .chains
            .as_deref()
            .and_then(|chains| chains.sequence.get(&(value, sequence)).copied());
        recorded
            .iter()
            .copied()
            .filter(move |entity| self.current_value(state, *entity) == Some(value))
            .chain(
                chain(&self.changed, head, |pending| pending.sequence_next)
                    .filter(move |arrival| !recorded.contains(arrival)),
            )
    }

    pub(super) fn blockers<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
    ) -> Option<bool> {
        blockers.clear();
        if let Some(key) = group.capacity_key(solution, entity, value) {
            let occupants = state.capacity_occupants(key);
            for occupant in occupants {
                if *occupant != entity
                    && self.current_value(state, *occupant).is_some_and(|current| {
                        group.capacity_key(solution, *occupant, current) == Some(key)
                    })
                {
                    blockers.push(*occupant);
                }
            }
            blockers.extend(
                self.capacity_chain(key)
                    .filter(|arrival| *arrival != entity && !occupants.contains(arrival)),
            );
        }

        let verdict = self.push_rule_blockers(state, group, solution, entity, value, blockers);
        blockers.sort_unstable();
        blockers.dedup();
        verdict
    }

    pub(super) fn assignment_allowed<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
    ) -> bool {
        group.value_is_legal(solution, entity, Some(value))
            && self.rule_allows(state, group, solution, entity, value)
    }

    fn push_rule_blockers<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
    ) -> Option<bool> {
        if !group.has_assignment_rule() {
            return None;
        }
        if self.rule_allows(state, group, solution, entity, value) {
            return Some(true);
        }
        let Some(sequence) = group.sequence_key(solution, entity, value) else {
            return Some(false);
        };
        for adjacent in [sequence.checked_sub(1), sequence.checked_add(1)]
            .into_iter()
            .flatten()
        {
            blockers.extend(
                self.members(state, value, adjacent)
                    .filter(|blocker| *blocker != entity),
            );
        }
        Some(false)
    }

    fn rule_allows<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
    ) -> bool {
        if !group.has_assignment_rule() {
            return true;
        }
        let Some(sequence) = group.sequence_key(solution, entity, value) else {
            return true;
        };
        if let Some(previous) = sequence.checked_sub(1) {
            if self.members(state, value, previous).any(|left| {
                left != entity
                    && !group.assignment_edge_allowed(solution, left, value, entity, value)
            }) {
                return false;
            }
        }
        if let Some(next) = sequence.checked_add(1) {
            if self.members(state, value, next).any(|right| {
                right != entity
                    && !group.assignment_edge_allowed(solution, entity, value, right, value)
            }) {
                return false;
            }
        }
        true
    }
}

fn link_row(entity: usize) -> u32 {
    u32::try_from(entity)
        .ok()
        .filter(|row| *row != NO_ENTITY)
        .expect("an assignment group holds fewer than u32::MAX rows")
}

fn chain(
    changed: &FastMap<usize, PendingValue>,
    head: Option<u32>,
    next: fn(&PendingValue) -> u32,
) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(head.map(|row| row as usize), move |entity| {
        let following = next(&changed[entity]);
        (following != NO_ENTITY).then_some(following as usize)
    })
}

fn unlink_from_chain<K>(
    changed: &mut FastMap<usize, PendingValue>,
    heads: &mut FastMap<K, u32>,
    key: K,
    entity: usize,
    link: fn(&mut PendingValue) -> &mut u32,
) where
    K: std::hash::Hash + Eq,
{
    let row = link_row(entity);
    let following = *link(changed.get_mut(&entity).expect("a linked row is pending"));
    let head = heads.get_mut(&key).expect("a linked row has a chain head");
    if *head == row {
        if following == NO_ENTITY {
            heads.remove(&key);
        } else {
            *head = following;
        }
        return;
    }
    let mut previous = *head as usize;
    loop {
        let next = link(changed.get_mut(&previous).expect("chain rows are pending"));
        if *next == row {
            *next = following;
            return;
        }
        previous = *next as usize;
    }
}
