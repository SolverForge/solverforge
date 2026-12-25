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
