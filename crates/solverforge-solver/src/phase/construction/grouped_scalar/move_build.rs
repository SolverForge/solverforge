use super::assignment_stream::Probes;
use solverforge_core::domain::PlanningSolution;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::context::{ScalarAssignmentBinding, ScalarCandidate, ScalarGroupBinding};
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};
use crate::planning::ScalarEdit;

pub(super) trait AssignmentEdit<'a, S> {
    fn from_binding(
        group: &'a ScalarAssignmentBinding<S>,
        row: usize,
        value: Option<usize>,
    ) -> Self;
    fn entity_index(&self) -> usize;
    fn to_value(&self) -> Option<usize>;
}

impl<'a, S> AssignmentEdit<'a, S> for ScalarEdit<S> {
    fn from_binding(
        group: &'a ScalarAssignmentBinding<S>,
        row: usize,
        value: Option<usize>,
    ) -> Self {
        group.edit(row, value)
    }

    fn entity_index(&self) -> usize {
        self.entity_index()
    }

    fn to_value(&self) -> Option<usize> {
        self.to_value()
    }
}

impl<'a, S> AssignmentEdit<'a, S> for CompoundScalarEdit<'a, S> {
    fn from_binding(
        group: &'a ScalarAssignmentBinding<S>,
        row: usize,
        value: Option<usize>,
    ) -> Self {
        group.target().compound_edit(row, value)
    }

    fn entity_index(&self) -> usize {
        self.entity_index
    }

    fn to_value(&self) -> Option<usize> {
        self.to_value
    }
}

pub(crate) fn compound_move_for_group_candidate<'a, S>(
    group: &'a ScalarGroupBinding<S>,
    solution: &S,
    candidate: &ScalarCandidate<S>,
) -> Option<CompoundScalarMove<'a, S>> {
    let mut edits = Vec::with_capacity(candidate.edits().len());
    for edit in candidate.edits() {
        let member = group.member_for_edit(edit)?;
        if !member.value_is_legal(solution, edit.entity_index(), edit.to_value()) {
            return None;
        }
        edits.push(member.compound_edit(edit.entity_index(), edit.to_value()));
    }

    Some(CompoundScalarMove::new(candidate.reason(), edits))
}

pub(super) fn compound_move_for_prevalidated_group_candidate<'a, S>(
    group: &'a ScalarGroupBinding<S>,
    candidate: &ScalarCandidate<S>,
) -> CompoundScalarMove<'a, S> {
    let edits = candidate
        .edits()
        .iter()
        .map(|edit| {
            let member = group
                .member_for_edit(edit)
                .expect("prevalidated grouped scalar candidate member must exist");
            member.compound_edit(edit.entity_index(), edit.to_value())
        })
        .collect();
    CompoundScalarMove::new(candidate.reason(), edits)
}

impl<'a, S> AssignmentEdit<'a, S> for (usize, Option<usize>) {
    fn from_binding(_: &'a ScalarAssignmentBinding<S>, row: usize, value: Option<usize>) -> Self {
        (row, value)
    }

    fn entity_index(&self) -> usize {
        self.0
    }

    fn to_value(&self) -> Option<usize> {
        self.1
    }
}

// Keep validation and materialization shared across scan callbacks. The
// coordinates already identify the target rows; no ScalarEdit buffer is needed.
#[inline(never)]
pub(super) fn move_from_coordinates<'a, S: PlanningSolution>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    edits: &[(usize, Option<usize>)],
    reason: &'static str,
    probes: &mut Probes<'_>,
) -> Option<CompoundScalarMove<'a, S>> {
    if !state.coordinates_feasible(group, solution, edits, probes) {
        return None;
    }
    compound_move_for_assignment_edits(group, solution, edits, reason, probes)
}

pub(super) fn compound_move_for_assignment_edits<'a, S>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    edits: &[impl AssignmentEdit<'a, S>],
    reason: &'static str,
    probes: &mut Probes<'_>,
) -> Option<CompoundScalarMove<'a, S>>
where
    S: PlanningSolution,
{
    if edits.is_empty() {
        return None;
    }

    // An assignment path names each row once; its few edits are checked for
    // a repeated row by a scan instead of a hashed set built per move.
    let mut compound_edits = Vec::with_capacity(edits.len());
    for (position, edit) in edits.iter().enumerate() {
        if edits[..position]
            .iter()
            .any(|earlier| earlier.entity_index() == edit.entity_index())
        {
            return None;
        }
        if !probes.legal(group, solution, edit.entity_index(), edit.to_value()) {
            return None;
        }
        compound_edits.push(
            group
                .target()
                .compound_edit(edit.entity_index(), edit.to_value()),
        );
    }

    Some(CompoundScalarMove::new(reason, compound_edits))
}
