use super::*;
use smallvec::SmallVec;

#[cfg(test)]
#[path = "membership/tests.rs"]
mod tests;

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
                self.rows[i].value() != update.value
                    || self.rows[i].capacity() != update.capacity_key
                    || self.rows[i].sequence() != update.sequence_key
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
        for &(end, value) in changed.iter().chain(&[(self.rows.len(), None)]) {
            for entity in start..end.min(self.placement_prefix) {
                let value = self.rows[entity].value();
                let was_required = self.required[entity];
                if value.is_none() && was_required {
                    // Sticky obligations have no keys until placed.
                    continue;
                }
                let required = was_required || group.is_required(solution, entity);
                let capacity_key = value.and_then(|v| group.capacity_key(solution, entity, v));
                let sequence_key = value.and_then(|v| group.sequence_key(solution, entity, v));
                if required != was_required
                    || capacity_key != self.rows[entity].capacity()
                    || sequence_key != self.rows[entity].sequence()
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
            if end == self.rows.len() {
                break;
            }
            debug_assert!(start <= end && self.rows[end].value() != value);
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
            if let Some(value) = self.rows[entity].value() {
                let value_changed = update.value != Some(value);
                if value_changed {
                    let count = self
                        .assigned_counts
                        .get_mut(&value)
                        .expect("assigned row has a count");
                    *count -= 1;
                    if *count == 0 {
                        self.assigned_counts.remove(&value);
                    }
                }
                if let Some(sequence) = self.rows[entity]
                    .sequence()
                    .filter(|&s| value_changed || update.sequence_key != Some(s))
                {
                    self.invalidate_run(value, sequence);
                    let removed =
                        remove_member(&mut self.assigned_by_sequence, (value, sequence), entity);
                    if let Some(axes) = self.axes.as_mut().filter(|_| removed) {
                        axes.remove(value, sequence);
                    }
                }
                // A value or metadata change need not move the capacity member.
                // Retracting it from a pair would force a full conflict-key scan.
                let old_capacity = self.rows[entity].capacity();
                if let Some(key) = old_capacity.filter(|&k| Some(k) != update.capacity_key) {
                    if let Some(keys) = &mut self.conflict_keys {
                        let members = self.occupancy.get_mut(&key).unwrap();
                        let pos = members.iter().position(|&row| row == entity).unwrap();
                        members.remove(pos);
                        match members.len() {
                            0 => {
                                self.occupancy.remove(&key);
                            }
                            1 => keys.clear(),
                            _ => {}
                        }
                    } else {
                        remove_member(&mut self.occupancy, key, entity);
                    }
                }
            }
        }
        let mut new_obligation = false;
        for update in updates {
            let entity = update.entity;
            let old_capacity = self.rows[entity].capacity();
            let old_sequence = self.rows[entity].sequence();
            let value_changed = self.rows[entity].value() != update.value;
            self.rows[entity] = Row::new(update.value, update.capacity_key, update.sequence_key);
            let required = update.required || (keep_required && self.required[entity]);
            if required != self.required[entity] {
                if required {
                    new_obligation |= update.value.is_none();
                    self.required_count += 1;
                } else {
                    self.required_count -= 1;
                }
                self.required[entity] = required;
            }
            if update.value.is_some() || !self.required[entity] {
                self.placement_prefix = self.placement_prefix.max(entity + 1);
            }
            if let Some(value) = update.value {
                if value_changed {
                    *self.assigned_counts.entry(value).or_default() += 1;
                }
                if let Some(sequence) = update
                    .sequence_key
                    .filter(|&s| value_changed || old_sequence != Some(s))
                {
                    if !self.run_lengths.is_empty() {
                        self.invalidate_run(value, sequence);
                        for neighbor in adjacent_sequences(sequence) {
                            self.invalidate_run(value, neighbor);
                        }
                    }
                    let inserted =
                        insert_member(&mut self.assigned_by_sequence, (value, sequence), entity);
                    if let Some(axes) = self.axes.as_mut().filter(|_| inserted) {
                        axes.insert(value, sequence);
                    }
                }
                if let Some(key) = update.capacity_key.filter(|&k| Some(k) != old_capacity) {
                    if let Some(keys) = &mut self.conflict_keys {
                        let members = self.occupancy.entry(key).or_default();
                        members.push(entity);
                        if members.len() == 2 {
                            keys.clear();
                        }
                    } else {
                        insert_member(&mut self.occupancy, key, entity);
                    }
                }
            }
        }
        new_obligation
    }
}

// Return whether the key itself left or entered the index.
fn remove_member<K: Eq + std::hash::Hash>(
    map: &mut FastMap<K, Members>,
    key: K,
    entity: usize,
) -> bool {
    let Some(members) = map.get_mut(&key) else {
        return false;
    };
    if let Ok(position) = members.binary_search(&entity) {
        members.remove(position);
    }
    if members.is_empty() {
        map.remove(&key);
        return true;
    }
    false
}

fn insert_member<K: Eq + std::hash::Hash>(
    map: &mut FastMap<K, Members>,
    key: K,
    entity: usize,
) -> bool {
    let members = map.entry(key).or_default();
    if let Err(position) = members.binary_search(&entity) {
        members.insert(position, entity);
        return members.len() == 1;
    }
    false
}
