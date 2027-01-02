use super::assignment_stream::{Discovery, Scan};
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::{AssignmentMoveIntent, ScalarAssignmentMoveOptions};
use super::assignment_path_overlay::AssignmentPathOverlay;
use super::assignment_state::ScalarAssignmentState;
use super::move_build::move_from_edits;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};
use solverforge_core::fast_hash::FastSet;

#[allow(clippy::too_many_arguments)]
pub(super) fn assignment_move_for_entity_value<'a, S, ShouldStop>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    assignment: AssignmentRequest,
    options: ScalarAssignmentMoveOptions,
    intent: AssignmentMoveIntent,
    edits: &mut Vec<CompoundScalarEdit<'a, S>>,
    should_stop: &mut ShouldStop,
) -> Option<CompoundScalarMove<'a, S>>
where
    S: PlanningSolution,
    ShouldStop: Discovery,
{
    if should_stop.poll() {
        return None;
    }
    let entity_index = assignment.entity_index;
    let value = assignment.value;
    if state.current_value(entity_index) == Some(value) {
        return None;
    }
    edits.clear();
    // With no optional blockers and no rematch, only the arrival can change.
    if assignment.depth == 0 && state.only_required() && state.current_value(entity_index).is_none()
    {
        if !should_stop
            .probes()
            .legal(group, solution, entity_index, Some(value))
            || !super::assignment_scarcity::direct_support(
                group,
                solution,
                state,
                entity_index,
                value,
                should_stop,
            )?
        {
            return None;
        }
        edits.reserve_exact(1);
        edits.push(group.target().compound_edit(entity_index, Some(value)));
        return move_from_edits(
            group,
            solution,
            edits,
            intent.reason,
            &mut should_stop.probes(),
        );
    }
    let mut overlay = state.take_path_overlay();
    overlay.clear();
    let mut scratch = state.take_path_scratch();
    let search = AugmentingPathSearch::new(group, solution, options, intent);
    let mut work = AssignmentPathWork::new(
        &mut overlay,
        &mut scratch.visiting,
        edits,
        &mut scratch.blockers,
    );
    let produced = search.discover(state, assignment, &mut work, should_stop);
    state.restore_path_scratch(scratch);
    let feasible = produced
        && state
            .window_feasible(group, solution, edits, should_stop)
            .unwrap_or(false);
    overlay.clear();
    state.restore_path_overlay(overlay);
    feasible
        .then(|| {
            move_from_edits(
                group,
                solution,
                edits,
                intent.reason,
                &mut should_stop.probes(),
            )
        })
        .flatten()
}

// Only a completed scan can establish that no optional blocker exists.
fn first_blocker(
    rows: &[usize],
    required: bool,
    is_required: impl Fn(usize) -> bool,
    scan: &mut impl Discovery,
) -> Option<Option<usize>> {
    for &row in rows {
        if scan.poll() {
            return None;
        }
        if is_required(row) == required {
            return Some(Some(row));
        }
    }
    Some(None)
}

#[cfg(test)]
#[path = "tests/blocker_selection.rs"]
mod blocker_selection;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(super) struct AssignmentRequest {
    entity_index: usize,
    value: usize,
    depth: usize,
}

impl AssignmentRequest {
    pub(super) fn root(entity_index: usize, value: usize, max_depth: usize) -> Self {
        Self {
            entity_index,
            value,
            depth: max_depth,
        }
    }
}

pub(super) struct AugmentingPathSearch<'a, 's, S> {
    group: &'a ScalarAssignmentBinding<S>,
    solution: &'s S,
    allow_optional_displacement: bool,
    value_candidate_limit: Option<usize>,
}

pub(super) struct AssignmentPathWork<'a, E> {
    overlay: &'a mut AssignmentPathOverlay,
    visiting: &'a mut FastSet<usize>,
    edits: &'a mut Vec<E>,
    blockers: &'a mut Vec<usize>,
}

impl<'a, E> AssignmentPathWork<'a, E> {
    pub(super) fn new(
        overlay: &'a mut AssignmentPathOverlay,
        visiting: &'a mut FastSet<usize>,
        edits: &'a mut Vec<E>,
        blockers: &'a mut Vec<usize>,
    ) -> Self {
        Self {
            overlay,
            visiting,
            edits,
            blockers,
        }
    }
}

impl<'a, 's, S> AugmentingPathSearch<'a, 's, S> {
    pub(super) fn new(
        group: &'a ScalarAssignmentBinding<S>,
        solution: &'s S,
        options: ScalarAssignmentMoveOptions,
        intent: AssignmentMoveIntent,
    ) -> Self {
        AugmentingPathSearch {
            group,
            solution,
            allow_optional_displacement: intent.allow_optional_displacement,
            value_candidate_limit: options.value_candidate_limit,
        }
    }

    pub(super) fn discover<ShouldStop>(
        &self,
        state: &ScalarAssignmentState,
        assignment: AssignmentRequest,
        work: &mut AssignmentPathWork<'_, CompoundScalarEdit<'a, S>>,
        should_stop: &mut ShouldStop,
    ) -> bool
    where
        ShouldStop: Discovery,
    {
        if should_stop.poll()
            || work.overlay.current_value(state, assignment.entity_index) == Some(assignment.value)
        {
            return false;
        }
        let (mark, prefix) = (work.overlay.checkpoint(), work.edits.len());
        let found = self.assign(state, assignment, work, &mut Scan::<_, 1>::new(should_stop));
        if !found {
            work.overlay.rollback(mark);
            work.edits.truncate(prefix);
        }
        found
    }

    fn assign<ShouldStop>(
        &self,
        state: &ScalarAssignmentState,
        assignment: AssignmentRequest,
        work: &mut AssignmentPathWork<'_, CompoundScalarEdit<'a, S>>,
        should_stop: &mut ShouldStop,
    ) -> bool
    where
        ShouldStop: Discovery,
    {
        if should_stop.poll() {
            return false;
        }
        let entity_index = assignment.entity_index;
        let value = assignment.value;
        if !should_stop
            .probes()
            .legal(self.group, self.solution, entity_index, Some(value))
        {
            return false;
        }
        if work.overlay.current_value(state, entity_index) == Some(value) {
            return true;
        }

        let mut scan =
            Scan::<_, { crate::phase::control::GENERATION_POLL_INTERVAL }>::new(should_stop);
        if work
            .overlay
            .capacity_blockers(
                state,
                self.group,
                self.solution,
                entity_index,
                value,
                work.blockers,
                &mut scan,
            )
            .is_none()
        {
            return false;
        }
        // A non-displacing path can only rematch required rows. Neither
        // sequence conflicts nor deeper searches can free these slots.
        if !self.allow_optional_displacement && !work.blockers.is_empty() {
            if assignment.depth == 0 {
                return false;
            }
            let Some(None) = first_blocker(
                work.blockers,
                false,
                |row| state.is_required(row),
                &mut scan,
            ) else {
                return false;
            };
        }
        let Some(mut rule_verdict) = work.overlay.complete_blockers(
            state,
            self.group,
            self.solution,
            entity_index,
            value,
            work.blockers,
            &mut scan,
        ) else {
            return false;
        };
        if self.allow_optional_displacement {
            let before = work.edits.len();
            for blocker in work.blockers.iter().copied() {
                if scan.poll() {
                    return false;
                }
                if state.is_required(blocker) {
                    continue;
                }
                work.overlay.set_value(state, blocker, None);
                work.edits
                    .push(self.group.target().compound_edit(blocker, None));
            }
            // Only a displacement invalidates the first blocker set and verdict.
            if work.edits.len() != before {
                let Some(updated) = work.overlay.blockers(
                    state,
                    self.group,
                    self.solution,
                    entity_index,
                    value,
                    work.blockers,
                    &mut scan,
                ) else {
                    return false;
                };
                rule_verdict = updated;
            }
        }

        if work.blockers.is_empty() {
            if !rule_verdict {
                return false;
            }
            work.overlay.set_value(state, entity_index, Some(value));
            work.edits
                .push(self.group.target().compound_edit(entity_index, Some(value)));
            return true;
        }

        if assignment.depth == 0 || !work.visiting.insert(entity_index) {
            return false;
        }

        let Some(Some(blocker)) =
            first_blocker(work.blockers, true, |row| state.is_required(row), &mut scan)
        else {
            work.visiting.remove(&entity_index);
            return false;
        };

        should_stop.probe();
        let Some(alternatives) = self.group.path_alternatives(
            self.solution,
            blocker,
            self.value_candidate_limit,
            || should_stop.poll(),
        ) else {
            work.visiting.remove(&entity_index);
            return false;
        };
        for alternative in alternatives {
            if should_stop.poll() {
                work.visiting.remove(&entity_index);
                return false;
            }
            if work.overlay.current_value(state, blocker) == Some(alternative) {
                continue;
            }
            let overlay_checkpoint = work.overlay.checkpoint();
            let edit_checkpoint = work.edits.len();
            if self.assign(
                state,
                AssignmentRequest {
                    entity_index: blocker,
                    value: alternative,
                    depth: assignment.depth - 1,
                },
                work,
                should_stop,
            ) {
                let reassign_verdict = work.overlay.blockers(
                    state,
                    self.group,
                    self.solution,
                    entity_index,
                    value,
                    work.blockers,
                    &mut Scan::<_, { crate::phase::control::GENERATION_POLL_INTERVAL }>::new(
                        should_stop,
                    ),
                );
                if reassign_verdict != Some(true) || !work.blockers.is_empty() {
                    work.overlay.rollback(overlay_checkpoint);
                    work.edits.truncate(edit_checkpoint);
                    if reassign_verdict.is_none() {
                        work.visiting.remove(&entity_index);
                        return false;
                    }
                    continue;
                }
                work.overlay.set_value(state, entity_index, Some(value));
                work.edits
                    .push(self.group.target().compound_edit(entity_index, Some(value)));
                work.visiting.remove(&entity_index);
                return true;
            }
            work.overlay.rollback(overlay_checkpoint);
            work.edits.truncate(edit_checkpoint);
        }

        work.visiting.remove(&entity_index);
        false
    }
}

/// Stage every arrival before searching: only occupants still blocking the
/// final window need a path. No speculative state escapes this call.
pub(super) fn repair_window<'a, S: PlanningSolution>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    options: ScalarAssignmentMoveOptions,
    edits: &mut Vec<CompoundScalarEdit<'a, S>>,
    control: &mut impl Discovery,
) -> Option<bool> {
    let anchors = edits.len();
    if anchors >= options.max_rematch_size || options.max_depth == 0 {
        return Some(false);
    }
    // A cancelled branch must not count as a rejected window, even if the
    // control reports the stop only once. Unwind before handing it back.
    let stop = &mut Scan::<_, 1>::new(control);
    let mut overlay = state.take_path_overlay();
    overlay.clear();
    let mut scratch = state.take_path_scratch();
    let search =
        AugmentingPathSearch::new(group, solution, options, AssignmentMoveIntent::optional());
    let pinned = |row| {
        S::HAS_PINNED_ENTITIES && solution.is_entity_pinned(group.target.descriptor_index, row)
    };
    let repaired = (|| {
        for edit in edits.iter() {
            if stop.poll() || pinned(edit.entity_index) {
                return false;
            }
            overlay.set_value(state, edit.entity_index, edit.to_value);
        }
        for i in 0..anchors {
            let row = edits[i].entity_index;
            let Some(target) = edits[i].to_value else {
                return false;
            };
            loop {
                if stop.poll() {
                    return false;
                }
                // An allowed neighbor may itself be an anchor. Only rematch
                // actual conflicts, rechecking after each displacement.
                let blocker =
                    match overlay.first_window_blocker(state, group, solution, row, target, stop) {
                        None => return false,
                        Some(None) => break,
                        Some(Some(blocker)) => blocker,
                    };
                let start = edits.len();
                if start >= options.max_rematch_size
                    || pinned(blocker)
                    || edits.iter().any(|e| e.entity_index == blocker)
                {
                    return false;
                }
                let depth = (options.max_depth - 1).min(options.max_rematch_size - start - 1);
                let mut resolved = false;
                stop.probe();
                let Some(alternatives) = group.path_alternatives(
                    solution,
                    blocker,
                    options.value_candidate_limit,
                    || stop.poll(),
                ) else {
                    return false;
                };
                for value in alternatives {
                    if stop.poll() {
                        return false;
                    }
                    let mark = overlay.checkpoint();
                    let mut work = AssignmentPathWork::new(
                        &mut overlay,
                        &mut scratch.visiting,
                        edits,
                        &mut scratch.blockers,
                    );
                    if search.discover(
                        state,
                        AssignmentRequest::root(blocker, value, depth),
                        &mut work,
                        stop,
                    ) && (start..edits.len()).all(|j| {
                        !pinned(edits[j].entity_index)
                            && !edits[..j]
                                .iter()
                                .any(|e| e.entity_index == edits[j].entity_index)
                    }) {
                        resolved = true;
                        break;
                    }
                    overlay.rollback(mark);
                    edits.truncate(start);
                }
                if !resolved {
                    return false;
                }
            }
        }
        !stop.poll()
            && state
                .window_feasible(group, solution, edits, stop)
                .unwrap_or(false)
    })();
    if !repaired {
        edits.truncate(anchors);
    }
    overlay.clear();
    state.restore_path_overlay(overlay);
    state.restore_path_scratch(scratch);
    (!stop.cancelled).then_some(repaired)
}
