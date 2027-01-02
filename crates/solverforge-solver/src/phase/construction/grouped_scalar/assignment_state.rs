use crate::builder::ScalarAssignmentBinding;
#[path = "assignment_overlay.rs"]
mod overlay;
#[path = "assignment_pressure.rs"]
mod pressure;

use super::assignment_path_overlay::AssignmentPathOverlay;
use overlay::OverlayScratch;

use smallvec::SmallVec;
use solverforge_core::fast_hash::{FastMap, FastSet};

mod membership;
mod row;
use row::Row;

#[cfg(test)]
#[path = "tests/capacity_order.rs"]
mod capacity_order;
#[cfg(test)]
#[path = "tests/membership_keys.rs"]
mod membership_keys;

/* The sorted rows of one index key. A capacity or sequence key holds one row
in a feasible plan, so its members stay inline and placing a row allocates
no member list. */
type Members = SmallVec<[usize; 2]>;

pub(crate) struct ScalarAssignmentState {
    pub(crate) committed_generation: Option<std::num::NonZeroU64>,
    rows: Vec<Row>,
    pub(super) positions: Option<Box<super::assignment_candidate::PositionOrder>>,
    required: Vec<bool>,
    required_count: usize,
    // Rows beyond this bound are unassigned with sticky obligations and no keys.
    placement_prefix: usize,
    occupancy: FastMap<usize, Members>,
    // Before the first repair open, capacity buckets use numeric membership.
    // Thereafter repair owns their order. An empty key list needs a rescan.
    conflict_keys: Option<Vec<usize>>,
    assigned_counts: FastMap<usize, usize>,
    assigned_by_sequence: FastMap<(usize, usize), Members>,
    pub(super) axes: Option<Box<super::assignment_value_index::SequenceAxes>>,
    /* Pooled scratch for the hot per-candidate feasibility path; each field
    serves one nesting level (take/restore, allocated once grown). */
    overlay: OverlayScratch,
    path_overlay: AssignmentPathOverlay,
    path_scratch: PathScratch,
    pub(crate) guide_penalties: bool,
    last_guidance: Option<(std::num::NonZeroU64, bool)>,
    pub(crate) sequence_target: Option<usize>,
    pressure_keys: Vec<pressure::PressureKey>,
    pub(super) pressure_rows: Vec<Vec<usize>>,
    target_keys: Vec<pressure::TargetKey>,
    pub(super) scarcity: super::assignment_entity::RankScratch,
    run_lengths: Vec<usize>,
}

/* The visited set and blocker list one augmenting-path discovery uses,
kept across discoveries so a discovery allocates nothing once they have
grown. */
#[derive(Default)]
pub(super) struct PathScratch {
    pub(super) visiting: FastSet<usize>,
    pub(super) blockers: Vec<usize>,
}

#[cfg(test)]
#[derive(Debug, Eq, PartialEq)]
pub(super) struct AssignmentIndexSnapshot {
    occupancy: Vec<(usize, Vec<usize>)>,
    assigned_counts: Vec<(usize, usize)>,
    assigned_by_sequence: Vec<((usize, usize), Vec<usize>)>,
}

impl ScalarAssignmentState {
    // A union can skip this leaf for any number of commits. Alternate on
    // distinct eligible opens, not on the parity of unrelated commits.
    pub(crate) fn guided_open(&mut self, current: std::num::NonZeroU64) -> bool {
        let guided = match self.last_guidance {
            None => current.get() % 2 == 1,
            Some((previous, guided)) if previous == current => guided,
            Some((_, guided)) => !guided,
        };
        self.last_guidance = Some((current, guided));
        guided
    }

    #[cfg(test)]
    pub(super) fn index_snapshot(&self) -> AssignmentIndexSnapshot {
        let mut occupancy = self
            .occupancy
            .iter()
            .map(|(key, entities)| (*key, entities.to_vec()))
            .collect::<Vec<_>>();
        occupancy.sort_by_key(|(key, _)| *key);
        let mut assigned_counts = self
            .assigned_counts
            .iter()
            .map(|(&value, &count)| (value, count))
            .collect::<Vec<_>>();
        assigned_counts.sort_by_key(|(key, _)| *key);
        let mut assigned_by_sequence = self
            .assigned_by_sequence
            .iter()
            .map(|(key, entities)| (*key, entities.to_vec()))
            .collect::<Vec<_>>();
        assigned_by_sequence.sort_by_key(|(key, _)| *key);
        AssignmentIndexSnapshot {
            occupancy,
            assigned_counts,
            assigned_by_sequence,
        }
    }

    pub(crate) fn new<S>(group: &ScalarAssignmentBinding<S>, solution: &S) -> Self {
        Self::build(group, solution, Vec::new(), false)
    }

    /* A construction generator's state. `retained` is the required-flag
    buffer of the construction's previous generator (empty for the first):
    construction keeps a row required once it has read as required (see
    `refresh_rows`), and the buffer moves in rather than being copied. */
    pub(super) fn retaining_required<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        retained: Vec<bool>,
    ) -> Self {
        Self::build(group, solution, retained, true)
    }

    fn build<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        mut required: Vec<bool>,
        keep_required: bool,
    ) -> Self {
        let entity_count = group.entity_count(solution);
        if required.len() != entity_count {
            required.clear();
            required.resize(entity_count, false);
        }
        let mut state = Self {
            committed_generation: None,
            rows: vec![Row::Empty; entity_count],
            positions: None,
            required,
            required_count: 0,
            placement_prefix: 0,
            occupancy: FastMap::default(),
            conflict_keys: None,
            assigned_counts: FastMap::default(),
            assigned_by_sequence: FastMap::default(),
            axes: None,
            overlay: OverlayScratch::default(),
            path_overlay: AssignmentPathOverlay::default(),
            path_scratch: PathScratch::default(),
            guide_penalties: false,
            last_guidance: None,
            sequence_target: None,
            pressure_keys: Vec::new(),
            pressure_rows: Vec::new(),
            target_keys: Vec::new(),
            scarcity: None,
            run_lengths: Vec::new(),
        };
        for entity in 0..entity_count {
            // Count retained obligations before refresh adds newly required rows.
            state.required_count += usize::from(state.required[entity]);
            state.refresh_rows(
                group,
                solution,
                std::iter::once((entity, group.current_value(solution, entity))),
                keep_required,
            );
            // Optional empty rows may not produce an update on first bind.
            if !state.required[entity] {
                state.placement_prefix = entity + 1;
            }
        }
        state
    }

    #[cfg(test)]
    pub(super) fn pressure_storage(&self) -> (*const (), usize) {
        (
            self.pressure_keys.as_ptr().cast(),
            self.pressure_keys.capacity(),
        )
    }

    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn only_required(&self) -> bool {
        self.required_count == self.rows.len()
    }

    pub(super) fn is_required(&self, entity_index: usize) -> bool {
        self.required.get(entity_index).copied().unwrap_or(false)
    }

    /* Hands the required-flag buffer to the next generator of the same
    construction; this state is dropped right after. */
    pub(super) fn take_required(&mut self) -> Vec<bool> {
        std::mem::take(&mut self.required)
    }

    pub(crate) fn current_value(&self, entity_index: usize) -> Option<usize> {
        self.rows.get(entity_index).copied().and_then(Row::value)
    }

    pub(super) fn recorded_sequence_key(&self, entity: usize) -> Option<usize> {
        self.rows.get(entity).copied().and_then(Row::sequence)
    }

    pub(super) fn sequence_entries(&self) -> impl ExactSizeIterator<Item = &(usize, usize)> {
        self.assigned_by_sequence.keys()
    }

    pub(super) fn sequence_rows(&self, value: usize, sequence: usize) -> Option<&[usize]> {
        self.assigned_by_sequence
            .get(&(value, sequence))
            .map(Members::as_slice)
    }

    pub(super) fn assigned_count(&self, value: usize) -> usize {
        self.assigned_counts.get(&value).copied().unwrap_or(0)
    }

    pub(super) fn take_path_overlay(&mut self) -> AssignmentPathOverlay {
        std::mem::take(&mut self.path_overlay)
    }

    pub(super) fn restore_path_overlay(&mut self, overlay: AssignmentPathOverlay) {
        self.path_overlay = overlay;
    }

    pub(super) fn take_path_scratch(&mut self) -> PathScratch {
        let mut scratch = std::mem::take(&mut self.path_scratch);
        scratch.visiting.clear();
        scratch.blockers.clear();
        scratch
    }

    pub(super) fn restore_path_scratch(&mut self, scratch: PathScratch) {
        self.path_scratch = scratch;
    }

    pub(super) fn capacity_occupants(&self, key: usize) -> &[usize] {
        self.occupancy
            .get(&key)
            .map(Members::as_slice)
            .unwrap_or(&[])
    }

    pub(super) fn sequence_members(&self, value: usize, sequence: usize) -> &[usize] {
        self.sequence_rows(value, sequence).unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn set_value<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: Option<usize>,
    ) {
        self.rows[entity] = Row::new(value, None, None);
        self.placement_prefix = self.placement_prefix.max(entity + 1);
        self.run_lengths.clear();
        self.occupancy.clear();
        self.conflict_keys = None;
        self.assigned_counts.clear();
        self.assigned_by_sequence.clear();
        self.axes = None;
        self.positions = None;
        for (entity, row) in self.rows.iter_mut().enumerate() {
            let value = row.value();
            *row = Row::new(
                value,
                value.and_then(|v| group.capacity_key(solution, entity, v)),
                value.and_then(|v| group.sequence_key(solution, entity, v)),
            );
            let Some(value) = value else {
                continue;
            };
            *self.assigned_counts.entry(value).or_default() += 1;
            if let Some(sequence) = row.sequence() {
                self.assigned_by_sequence
                    .entry((value, sequence))
                    .or_default()
                    .push(entity);
            }
            if let Some(key) = row.capacity() {
                self.occupancy.entry(key).or_default().push(entity);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn assignment_allowed<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
    ) -> bool {
        if !group.value_is_legal(solution, entity, Some(value)) || !group.has_assignment_rule() {
            return group.value_is_legal(solution, entity, Some(value));
        }
        let Some(sequence) = group.sequence_key(solution, entity, value) else {
            return true;
        };
        adjacent_sequences(sequence).all(|adjacent| {
            self.sequence_members(value, adjacent)
                .iter()
                .copied()
                .filter(|neighbor| *neighbor != entity)
                .all(|neighbor| {
                    if adjacent < sequence {
                        group.assignment_edge_allowed(solution, neighbor, value, entity, value)
                    } else {
                        group.assignment_edge_allowed(solution, entity, value, neighbor, value)
                    }
                })
        })
    }

    #[cfg(test)]
    pub(super) fn blockers<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
    ) -> Option<bool> {
        blockers.clear();
        if let Some(key) = group.capacity_key(solution, entity, value) {
            blockers.extend(
                self.capacity_occupants(key)
                    .iter()
                    .copied()
                    .filter(|occupant| *occupant != entity),
            );
        }
        let verdict = group.has_assignment_rule().then(|| {
            let allowed = self.assignment_allowed(group, solution, entity, value);
            if !allowed {
                if let Some(sequence) = group.sequence_key(solution, entity, value) {
                    for adjacent in adjacent_sequences(sequence) {
                        blockers.extend(
                            self.sequence_members(value, adjacent)
                                .iter()
                                .copied()
                                .filter(|blocker| *blocker != entity),
                        );
                    }
                }
            }
            allowed
        });
        blockers.sort_unstable();
        blockers.dedup();
        verdict
    }

    pub(super) fn prepare_capacity_conflicts<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        use super::assignment_candidate::check_chunk;
        use crate::phase::control::sort_observed;
        let keys = self.conflict_keys.get_or_insert_default();
        if keys.is_empty() {
            for (i, (&key, members)) in self.occupancy.iter().enumerate() {
                if check_chunk(i, stop).is_none() {
                    keys.clear();
                    return None;
                }
                if members.len() > 1 {
                    keys.push(key);
                }
            }
        }
        // Solution-wide order hooks can change even when no membership changed.
        // Check the retained order before sorting. A stop leaves complete buckets
        // and a complete key set; retry revalidates both against the solution.
        let required = &self.required;
        let rank = |&row: &usize| (!required[row], group.entity_order_key(solution, row), row);
        for (i, key) in keys.iter().enumerate() {
            check_chunk(i, stop)?;
            let members = self.occupancy.get_mut(key).unwrap();
            let mut previous = rank(&members[0]);
            let mut ordered = true;
            for (pos, row) in members.iter().enumerate().skip(1) {
                check_chunk(pos, stop)?;
                let current = rank(row);
                ordered &= previous <= current;
                previous = current;
            }
            if !ordered {
                sort_observed(members, |a, b| rank(a).cmp(&rank(b)), &mut *stop)?;
            }
        }
        if stop() {
            return None;
        }
        let first = |key: &usize| (rank(&self.occupancy[key][0]), *key);
        if let Some(head) = keys.first() {
            let mut previous = first(head);
            for (pos, key) in keys.iter().enumerate().skip(1) {
                check_chunk(pos, stop)?;
                let current = first(key);
                if previous > current {
                    sort_observed(keys, |a, b| first(a).cmp(&first(b)), stop)?;
                    break;
                }
                previous = current;
            }
        }
        Some(())
    }

    pub(super) fn capacity_conflict(&self, position: usize) -> Option<&[usize]> {
        let key = self.conflict_keys.as_ref()?.get(position)?;
        Some(&self.occupancy[key])
    }
}

pub(super) fn adjacent_sequences(sequence: usize) -> impl Iterator<Item = usize> {
    [sequence.checked_sub(1), sequence.checked_add(1)]
        .into_iter()
        .flatten()
}
