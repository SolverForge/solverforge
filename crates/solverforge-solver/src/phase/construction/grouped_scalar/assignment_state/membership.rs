use super::*;
use smallvec::SmallVec;

struct MembershipUpdate {
    entity: usize,
    value: Option<usize>,
    required: bool,
    capacity_key: Option<usize>,
    sequence_key: Option<usize>,
}

impl ScalarAssignmentState {
    /* Refreshes `rows` from the solution. With `keep_required`, as
    construction passes, a row that was required stays required: a predicate
    over the row's own value (required while unassigned) reads false for a
    row a placement just assigned, and were that row optional again the next
    required placement could displace it, the two rows trading the value
    forever. */
    pub(crate) fn refresh_rows<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        rows: impl IntoIterator<Item = (usize, Option<usize>)>,
        keep_required: bool,
    ) -> bool {
        let updates: SmallVec<[MembershipUpdate; 8]> = rows
            .into_iter()
            .map(|(entity, value)| MembershipUpdate {
                entity,
                value,
                required: group.is_required(solution, entity),
                capacity_key: value.and_then(|value| group.capacity_key(solution, entity, value)),
                sequence_key: value.and_then(|value| group.sequence_key(solution, entity, value)),
            })
            .filter(|update| {
                let i = update.entity;
                self.values[i] != update.value
                    || self.capacity_keys[i] != update.capacity_key
                    || self.sequence_keys[i] != update.sequence_key
                    || self.required[i] != (update.required || (keep_required && self.required[i]))
            })
            .collect();
        self.apply_updates(updates, keep_required)
    }

    // Only the placement writes genuine values. Solution-wide hooks can
    // still rekey other rows, so refresh those against their retained values.
    pub(in crate::phase::construction::grouped_scalar) fn refresh_placement<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        changed: &[(usize, Option<usize>)],
    ) -> bool {
        let mut updates = SmallVec::new();
        // A placement supplies sorted, distinct edits. Scan the untouched
        // intervals without merging an edit iterator into every row probe.
        let mut start = 0;
        for &(end, value) in changed.iter().chain(&[(self.values.len(), None)]) {
            for entity in start..end.min(self.placement_prefix) {
                let value = self.values[entity];
                let was_required = self.required[entity];
                if value.is_none() && was_required {
                    // Sticky obligations have no keys until placed.
                    continue;
                }
                let required = was_required || group.is_required(solution, entity);
                let capacity_key = value.and_then(|v| group.capacity_key(solution, entity, v));
                let sequence_key = value.and_then(|v| group.sequence_key(solution, entity, v));
                if required != was_required
                    || capacity_key != self.capacity_keys[entity]
                    || sequence_key != self.sequence_keys[entity]
                {
                    updates.push(MembershipUpdate {
                        entity,
                        value,
                        required,
                        capacity_key,
                        sequence_key,
                    });
                }
            }
            if end == self.values.len() {
                break;
            }
            debug_assert!(start <= end && self.values[end] != value);
            updates.push(MembershipUpdate {
                entity: end,
                value,
                required: self.required[end] || group.is_required(solution, end),
                capacity_key: value.and_then(|v| group.capacity_key(solution, end, v)),
                sequence_key: value.and_then(|v| group.sequence_key(solution, end, v)),
            });
            start = end + 1;
        }
        self.apply_updates(updates, true)
    }

    fn apply_updates(
        &mut self,
        updates: SmallVec<[MembershipUpdate; 8]>,
        keep_required: bool,
    ) -> bool {
        // Retract every old row before inserting any final membership. Keys come
        // from the base, never from callbacks evaluated on the changed solution.
        for update in &updates {
            let entity = update.entity;
            if let Some(value) = self.values[entity] {
                remove_member(&mut self.assigned_by_value, value, entity);
                if let Some(sequence) = self.sequence_keys[entity] {
                    self.invalidate_run(value, sequence);
                    remove_member(&mut self.assigned_by_sequence, (value, sequence), entity);
                }
                if let Some(key) = self.capacity_keys[entity] {
                    remove_member(&mut self.occupancy, key, entity);
                }
            }
        }
        let new_obligation = updates
            .iter()
            .any(|u| u.value.is_none() && u.required && !self.required[u.entity]);
        for update in updates {
            let entity = update.entity;
            self.values[entity] = update.value;
            self.required[entity] = update.required || (keep_required && self.required[entity]);
            self.only_required &= self.required[entity];
            if update.value.is_some() || !self.required[entity] {
                self.placement_prefix = self.placement_prefix.max(entity + 1);
            }
            self.capacity_keys[entity] = update.capacity_key;
            self.sequence_keys[entity] = update.sequence_key;
            if let Some(value) = update.value {
                insert_member(&mut self.assigned_by_value, value, entity);
                if let Some(sequence) = update.sequence_key {
                    if !self.run_lengths.is_empty() {
                        self.invalidate_run(value, sequence);
                        for neighbor in adjacent_sequences(sequence) {
                            self.invalidate_run(value, neighbor);
                        }
                    }
                    insert_member(&mut self.assigned_by_sequence, (value, sequence), entity);
                }
                if let Some(key) = update.capacity_key {
                    insert_member(&mut self.occupancy, key, entity);
                }
            }
        }
        new_obligation
    }
}

fn remove_member<K: Eq + std::hash::Hash>(map: &mut FastMap<K, Members>, key: K, entity: usize) {
    let Some(members) = map.get_mut(&key) else {
        return;
    };
    if let Ok(position) = members.binary_search(&entity) {
        members.remove(position);
    }
    if members.is_empty() {
        map.remove(&key);
    }
}

fn insert_member<K: Eq + std::hash::Hash>(map: &mut FastMap<K, Members>, key: K, entity: usize) {
    let members = map.entry(key).or_default();
    if let Err(position) = members.binary_search(&entity) {
        members.insert(position, entity);
    }
}
