use super::*;

impl ListPrecedenceState {
    pub(super) fn take_route_change_scratch(&mut self) -> RouteChange {
        std::mem::take(&mut self.scratch_route_change)
    }

    pub(super) fn restore_route_change_scratch(&mut self, change: RouteChange) {
        self.scratch_route_change = change;
    }

    pub(super) fn defer_removed_edges(&mut self, change: &RouteChange) {
        if change.removed_edges.is_empty() {
            return;
        }
        self.deferred_seed_stamp = self.deferred_seed_stamp.wrapping_add(1);
        if self.deferred_seed_stamp == 0 {
            self.deferred_seed_seen
                .iter_mut()
                .for_each(|stamp| *stamp = 0);
            self.deferred_seed_stamp = 1;
        }
        if self.deferred_seed_seen.len() < self.node_count {
            self.deferred_seed_seen.resize(self.node_count, 0);
        }
        for edge in &change.removed_edges {
            let node = edge.1;
            if self.deferred_seed_seen[node] == self.deferred_seed_stamp {
                continue;
            }
            self.deferred_seed_seen[node] = self.deferred_seed_stamp;
            self.deferred_seeds.push(edge.1);
        }
    }

    fn begin_diff(&mut self) {
        self.scratch_assignment_keys.clear();
        self.scratch_edge_keys.clear();
    }

    pub(super) fn flush_pending_retractions<S>(
        &mut self,
        change: &mut RouteChange,
        inserted_owner: OwnerId,
        solution: &S,
        access: ListPrecedenceAccess<S>,
    ) {
        self.begin_diff();
        self.record_pending_retractions(inserted_owner, solution, access);
        if !self.scratch_assignment_keys.is_empty() {
            self.apply_counts(change);
            self.defer_removed_edges(change);
        }
    }

    fn record_pending_retractions<S>(
        &mut self,
        inserted_owner: OwnerId,
        solution: &S,
        access: ListPrecedenceAccess<S>,
    ) {
        for index in 0..self.pending_retractions.len() {
            let owner = self.pending_retractions[index];
            if std::mem::take(&mut self.pending_retracted[owner]) && owner != inserted_owner {
                let mut slots = std::mem::take(&mut self.owner_elements[owner]);
                self.record_range(solution, access, owner, &slots, 0..slots.len(), false);
                slots.clear();
                self.owner_elements[owner] = slots;
                if !std::mem::replace(&mut self.absent[owner], true) {
                    self.absent_count += 1;
                }
            }
        }
        self.pending_retractions.clear();
    }

    pub(super) fn apply_splices<S>(
        &mut self,
        change: &mut RouteChange,
        solution: &S,
        cuts: &[crate::ListSplice],
        access: ListPrecedenceAccess<S>,
    ) {
        // All writes are visible on the first insert. Net the whole batch before
        // refreshing, including arcs that migrated intact between owners.
        let first = cuts[0].owner;
        for cut in cuts {
            self.pending_retracted[cut.owner] = false;
            self.batch_applied[cut.owner] = cut.owner != first;
        }
        self.begin_diff();
        // An open owner can donate an intact segment to this batch. Count its
        // departure in the same diff so surviving arcs never leave the graph.
        self.record_pending_retractions(first, solution, access);
        for group in cuts.chunk_by(|a, b| a.owner == b.owner) {
            let owner = group[0].owner;
            if self.absent[owner] {
                // An intervening ordinary insert already flushed this baseline.
                self.record_replacement(solution, owner, access);
                continue;
            }
            let mut slots = std::mem::take(&mut self.owner_elements[owner]);
            let original_len = slots.len();
            for cut in group {
                let start = slots.len() - (original_len - cut.start);
                let old_end = start + cut.removed;
                let new_end = start + cut.inserted;
                self.record_range(solution, access, owner, &slots, start..old_end, false);
                // Keep holes in descriptor coordinates. The sentinel breaks both
                // incident arcs and never indexes a node array.
                let nodes = (start..new_end).map(|pos| {
                    (access.list_get)(solution, owner, pos)
                        .unwrap_or(self.node_count)
                        .min(self.node_count)
                });
                slots.splice(start..old_end, nodes);
                self.record_range(solution, access, owner, &slots, start..new_end, true);
            }
            self.owner_elements[owner] = slots;
        }
        self.apply_counts(change);
    }

    pub(super) fn replace_owner_route_scratch_with<S>(
        &mut self,
        change: &mut RouteChange,
        solution: &S,
        owner: OwnerId,
        access: ListPrecedenceAccess<S>,
    ) {
        self.begin_diff();
        self.record_replacement(solution, owner, access);
        self.apply_counts(change);
    }

    fn record_replacement<S>(
        &mut self,
        solution: &S,
        owner: OwnerId,
        access: ListPrecedenceAccess<S>,
    ) {
        let old = std::mem::take(&mut self.owner_elements[owner]);
        let mut new = std::mem::take(&mut self.scratch_elements);
        new.clear();
        new.extend((0..(access.list_len)(solution, owner)).map(|pos| {
            (access.list_get)(solution, owner, pos)
                .unwrap_or(self.node_count)
                .min(self.node_count)
        }));
        let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let suffix = old[start..]
            .iter()
            .rev()
            .zip(new[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        self.record_range(
            solution,
            access,
            owner,
            &old,
            start..old.len() - suffix,
            false,
        );
        self.record_range(
            solution,
            access,
            owner,
            &new,
            start..new.len() - suffix,
            true,
        );
        self.owner_elements[owner] = new;
        self.scratch_elements = old;
        if std::mem::take(&mut self.absent[owner]) {
            self.absent_count -= 1;
        }
    }

    fn record_range<S>(
        &mut self,
        solution: &S,
        access: ListPrecedenceAccess<S>,
        owner: OwnerId,
        slots: &[NodeId],
        range: std::ops::Range<usize>,
        added: bool,
    ) {
        let around = range.start.saturating_sub(1)..(range.end + 1).min(slots.len());
        for &node in &slots[range] {
            if node == self.node_count {
                adjust(&mut self.owner_invalid_total, added);
                continue;
            }
            if access
                .expected_owner
                .and_then(|get| get(solution, node))
                .is_some_and(|expected| expected != owner)
            {
                adjust(&mut self.owner_violation_total, added);
            }
            count(
                &mut self.scratch_assignment_counts,
                &mut self.scratch_assignment_keys,
                node,
                added,
            );
        }
        for pair in slots[around].windows(2) {
            if pair[0] != self.node_count && pair[1] != self.node_count {
                count(
                    &mut self.scratch_edge_counts,
                    &mut self.scratch_edge_keys,
                    (pair[0], pair[1]),
                    added,
                );
            }
        }
    }

    fn apply_counts(&mut self, change: &mut RouteChange) {
        change.added_edges.clear();
        change.removed_edges.clear();
        for index in 0..self.scratch_assignment_keys.len() {
            let node = self.scratch_assignment_keys[index];
            let (removed, added) = self.scratch_assignment_counts.remove(&node).unwrap();
            self.adjust_assignment(node, self.assigned_counts[node] - removed + added);
        }
        for index in 0..self.scratch_edge_keys.len() {
            let edge = self.scratch_edge_keys[index];
            let (old_count, new_count) = self.scratch_edge_counts.remove(&edge).unwrap();
            if old_count > new_count {
                for _ in 0..(old_count - new_count) {
                    if self.remove_edge(edge) {
                        change.removed_edges.push(edge);
                    }
                }
            } else if new_count > old_count {
                for _ in 0..(new_count - old_count) {
                    if self.add_edge(edge) {
                        change.added_edges.push(edge);
                    }
                }
            }
        }
    }
}

fn adjust(total: &mut usize, added: bool) {
    if added {
        *total += 1;
    } else {
        *total -= 1;
    }
}

fn count<K: Copy + Eq + std::hash::Hash>(
    counts: &mut HashMap<K, (usize, usize)>,
    keys: &mut Vec<K>,
    key: K,
    added: bool,
) {
    let entry = counts.entry(key).or_insert_with(|| {
        keys.push(key);
        (0, 0)
    });
    if added {
        entry.1 += 1;
    } else {
        entry.0 += 1;
    }
}
