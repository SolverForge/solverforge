use super::super::assignment_path::repair_window;
use super::super::assignment_stream::{Discovery, Scan};
use super::{
    move_from_edits, AssignedValueSequenceIndex, CompoundScalarMove, PlanningSolution,
    ScalarAssignmentBinding, ScalarAssignmentState, ValueBlockReassignmentCursor,
};

impl ValueBlockReassignmentCursor {
    // Join two stretches by moving whole donor runs. A source may change
    // inside the gap, unlike a directed pair window. Sequence keys rotate
    // for traversal only; all adjacency below uses declared coordinates.
    pub(super) fn run_bridge<'a, S: PlanningSolution>(
        &self,
        index: &AssignedValueSequenceIndex,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop: &mut impl Discovery,
    ) -> Option<Option<CompoundScalarMove<'a, S>>> {
        if index.values.len() < 2 || index.sequence_keys.len() < 4 {
            return Some(None);
        }
        // Joined score groups can have ambiguous provenance. In that case
        // use the ordinary rotating nominee rather than attributing blame.
        let target = index.target.unwrap_or(index.values[0]);
        let limit = self
            .options
            .max_rematch_size
            .min(index.sequence_keys.len() - 2);
        let mut candidates = Vec::new();
        let mut edits = Vec::new();
        'gap: for &left in index.sequence_keys.iter() {
            if stop.poll() {
                return None;
            }
            if state.sequence_rows(target, left).is_none() {
                continue;
            }
            let mut end = left;
            loop {
                let Some(next) = end.checked_add(1) else {
                    continue 'gap;
                };
                if state.sequence_rows(target, next).is_some() {
                    break;
                }
                if next - left > limit {
                    continue 'gap;
                }
                if stop.poll() {
                    return None;
                }
                end = next;
            }
            if end - left < 2 {
                continue;
            }
            edits.clear();
            let mut key = left + 1;
            'segment: while key <= end {
                let mark = edits.len();
                'donor: for &source in index.values.iter() {
                    if stop.poll() {
                        return None;
                    }
                    if state.sequence_rows(source, key).is_none()
                        || state.sequence_rows(source, key - 1).is_some()
                    {
                        continue;
                    }
                    edits.truncate(mark);
                    let mut point = key;
                    while let Some(rows) = state.sequence_rows(source, point) {
                        if stop.poll() {
                            return None;
                        }
                        let &[row] = rows else { continue 'donor };
                        if point > end
                            || group.sequence_key(solution, row, target) != Some(point)
                            || (S::HAS_PINNED_ENTITIES
                                && solution.is_entity_pinned(group.target.descriptor_index, row))
                        {
                            continue 'donor;
                        }
                        candidates.clear();
                        stop.probe();
                        group.target.extend_candidate_values(
                            solution,
                            row,
                            self.options.value_candidate_limit,
                            &mut candidates,
                        );
                        if !candidates.contains(&target) {
                            continue 'donor;
                        }
                        edits.push(group.target().compound_edit(row, Some(target)));
                        point += 1;
                    }
                    // A later donor can vacate a slot needed by this run.
                    // Only the complete bridge has residual obligations.
                    if point > end
                        && !state.scalar_edits_feasible(group, solution, &edits, &mut stop.probes())
                    {
                        let mut repair = Scan::<_, 1>::new(stop);
                        let repaired = repair_window(
                            group,
                            solution,
                            state,
                            self.options,
                            &mut edits,
                            &mut repair,
                        );
                        if repair.cancelled {
                            return None;
                        }
                        if !repaired {
                            continue 'donor;
                        }
                    }
                    key = point;
                    continue 'segment;
                }
                continue 'gap;
            }
            if let Some(candidate) = move_from_edits(
                group,
                solution,
                &mut edits,
                "scalar_assignment_value_block_reassignment",
                &mut stop.probes(),
            ) {
                return Some(Some(candidate));
            }
        }
        Some(None)
    }
}
