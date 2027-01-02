use super::ScalarAssignmentState;

/* An owned copy of the indexes, sorted by key. Tests hold it while a search
mutates the state, so it cannot borrow. Member order is kept as recorded. */
#[derive(Debug, Eq, PartialEq)]
pub(in crate::phase::construction::grouped_scalar) struct AssignmentIndexSnapshot {
    occupancy: Vec<(usize, Vec<usize>)>,
    assigned_counts: Vec<(usize, usize)>,
    assigned_by_sequence: Vec<((usize, usize), Vec<usize>)>,
}

impl ScalarAssignmentState {
    pub(in crate::phase::construction::grouped_scalar) fn index_snapshot(
        &self,
    ) -> AssignmentIndexSnapshot {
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
}
