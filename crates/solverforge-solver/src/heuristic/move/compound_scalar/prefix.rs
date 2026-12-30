use super::super::list_kernel::{Control, RepairBudget};
use super::{CompoundScalarEdit, CompoundScalarMove, Director, PlanningSolution, SmallVec};

impl<S: PlanningSolution> CompoundScalarMove<'_, S> {
    /// Score complete interval boundaries in one transaction. Each interval
    /// row belongs to a single bucket and contributes one scalar edit.
    pub(crate) fn trial_prefixes<D: Director<S>, F: Fn() -> bool>(
        &self,
        director: &mut D,
        budget: &mut RepairBudget<'_, F>,
    ) -> Option<(S::Score, usize)> {
        let ends = self.prefix_ends()?;
        let solution = director.working_solution();
        let mut undo = SmallVec::<[Option<usize>; 8]>::new();
        let mut first = 0;
        let mut changed = false;
        let mut count = 0;
        // Check pins and value ranges before any preview changes the solution.
        // An illegal edit rules out every longer prefix, not the shorter ones.
        'validate: for &end in ends {
            if !budget.poll() {
                return None;
            }
            for edit in &self.edits[undo.len()..end] {
                if (S::HAS_PINNED_ENTITIES
                    && solution.is_entity_pinned(edit.descriptor_index, edit.entity_index))
                    || !edit.value_is_legal(solution)
                {
                    break 'validate;
                }
                let old = edit.current_value(solution);
                changed |= old != edit.to_value;
                undo.push(old);
            }
            count += 1;
            // The caller has already reserved the first score.
            if !changed {
                first = count;
            } else if budget.limit == Some((count - first - 1) as u64) {
                break;
            }
        }
        if first == count {
            return None;
        }
        let ends = &ends[first..count];
        let mark = director.snapshot_score_state();
        let mut applied = 0;
        let mut best = None;
        for &end in ends {
            if !budget.poll() {
                break;
            }
            let segment = &self.edits[applied..end];
            write_rows(director, segment, segment.iter().map(|edit| edit.to_value));
            budget.record.edits += segment.len() as u64;
            applied = end;
            let score = director.calculate_score();
            if budget.record.scalar_scored {
                budget.record.scores += 1;
            }
            budget.record.scalar_scored = true;
            if best.is_none_or(|(previous, _)| score > previous) {
                best = Some((score, end));
            }
        }
        write_rows(director, &self.edits[..applied], undo.into_iter());
        director.restore_score_state(mark);
        if budget.poll() {
            best
        } else {
            None
        }
    }
}

fn write_rows<S: PlanningSolution, D: Director<S>>(
    director: &mut D,
    rows: &[CompoundScalarEdit<'_, S>],
    values: impl Iterator<Item = Option<usize>>,
) {
    for row in rows {
        director.before_variable_changed(row.descriptor_index, row.entity_index);
    }
    for (row, value) in rows.iter().zip(values) {
        row.set_value(director.working_solution_mut(), value);
    }
    for row in rows.iter().rev() {
        director.after_variable_changed(row.descriptor_index, row.entity_index);
    }
}
