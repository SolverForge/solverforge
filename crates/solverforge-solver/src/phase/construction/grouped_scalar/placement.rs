use solverforge_core::domain::PlanningSolution;
use solverforge_core::fast_hash::FastSet;

use crate::builder::context::{ScalarCandidate, ScalarGroupBinding};
use crate::descriptor::ResolvedVariableBinding;
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};
use crate::phase::construction::{ConstructionGroupSlotId, ConstructionSlotId};
use crate::phase::control::{sort_observed, GENERATION_POLL_INTERVAL};

// Share a single work budget across nested scans, including short comparisons.
pub(super) struct ProviderScan<'a, F> {
    remaining: usize,
    should_stop: &'a mut F,
}

impl<'a, F: FnMut() -> bool> ProviderScan<'a, F> {
    pub(super) fn new(should_stop: &'a mut F) -> Self {
        Self {
            remaining: GENERATION_POLL_INTERVAL,
            should_stop,
        }
    }

    pub(super) fn step(&mut self) -> Option<()> {
        self.remaining -= 1;
        if self.remaining == 0 {
            self.remaining = GENERATION_POLL_INTERVAL;
            if (self.should_stop)() {
                return None;
            }
        }
        Some(())
    }

    fn find<'b, T>(
        &mut self,
        rows: &'b [T],
        matches: impl Fn(&T) -> bool,
    ) -> Option<Option<&'b T>> {
        for row in rows {
            self.step()?;
            if matches(row) {
                return Some(Some(row));
            }
        }
        Some(None)
    }

    pub(super) fn equal<T: PartialEq>(&mut self, left: &[T], right: &[T]) -> Option<bool> {
        if left.len() != right.len() {
            return Some(false);
        }
        for (a, b) in left.iter().zip(right) {
            self.step()?;
            if a != b {
                return Some(false);
            }
        }
        Some(true)
    }

    pub(super) fn same_candidate<S>(
        &mut self,
        seen: &ScalarCandidate<S>,
        candidate: &ScalarCandidate<S>,
    ) -> Option<bool> {
        self.step()?;
        Some(
            seen.construction_slot_key() == candidate.construction_slot_key()
                && seen.construction_entity_order_key()
                    == candidate.construction_entity_order_key()
                && seen.construction_value_order_key() == candidate.construction_value_order_key()
                && self.equal(seen.reason().as_bytes(), candidate.reason().as_bytes())?
                && self.equal(seen.edits(), candidate.edits())?,
        )
    }
}

pub(super) struct CandidateTarget {
    pub(super) slots: Vec<ConstructionSlotId>,
    pub(super) keep_current_legal: bool,
    pub(super) changed: bool,
}

// Outer None aborts the batch; Some(None) rejects only this candidate.
pub(super) fn scalar_slots_for_candidate<S>(
    group: &ScalarGroupBinding<S>,
    scalar_bindings: &[ResolvedVariableBinding<S>],
    solution: &S,
    candidate: &ScalarCandidate<S>,
    scan: &mut ProviderScan<'_, impl FnMut() -> bool>,
) -> Option<Option<CandidateTarget>>
where
    S: PlanningSolution,
{
    let mut targets =
        FastSet::with_capacity_and_hasher(candidate.edits().len(), Default::default());
    let mut slots = Vec::with_capacity(candidate.edits().len());
    let mut keep_current_legal = true;
    let mut has_unfinished_unassigned_slot = false;
    let mut changed = false;

    for edit in candidate.edits() {
        scan.step()?;
        if !targets.insert((
            edit.descriptor_index(),
            edit.entity_index(),
            edit.variable_name(),
        )) {
            return Some(None);
        }
        let Some(member) = scan.find(group.members(), |member| {
            member.descriptor_index == edit.descriptor_index()
                && member.variable_name == edit.variable_name()
        })?
        else {
            return Some(None);
        };
        let legal = match edit.to_value() {
            None => member.value_is_legal(solution, edit.entity_index(), None),
            Some(value) => match member.legal_slice(solution, edit.entity_index()) {
                Some(values) => scan.find(values, |allowed| *allowed == value)?.is_some(),
                None => member.value_is_legal(solution, edit.entity_index(), Some(value)),
            },
        };
        if !legal {
            return Some(None);
        }
        let Some(binding) = scan.find(scalar_bindings, |binding| {
            binding.descriptor_index == member.descriptor_index
                && binding.variable_index == member.variable_index
        })?
        else {
            return Some(None);
        };
        let current = member.current_value(solution, edit.entity_index());
        changed |= current != edit.to_value();
        has_unfinished_unassigned_slot |= current.is_none();
        keep_current_legal &= member.allows_unassigned;
        slots.push(binding.slot_id(edit.entity_index()));
    }
    if !has_unfinished_unassigned_slot {
        return Some(None);
    }
    sort_observed(&mut slots, Ord::cmp, &mut *scan.should_stop)?;
    let mut unique = 1;
    for index in 1..slots.len() {
        scan.step()?;
        if slots[index] != slots[unique - 1] {
            if index != unique {
                slots.swap(index, unique);
            }
            unique += 1;
        }
    }
    slots.truncate(unique);
    Some(Some(CandidateTarget {
        slots,
        keep_current_legal,
        changed,
    }))
}

pub(super) fn assignment_group_slot(
    group_index: usize,
    entity_index: usize,
) -> ConstructionGroupSlotId {
    ConstructionGroupSlotId::new(group_index, entity_index)
}

pub(super) fn principal_assignment_edit<'m, 'a, S>(
    mov: &'m CompoundScalarMove<'a, S>,
    entity_index: usize,
) -> Option<&'m CompoundScalarEdit<'a, S>> {
    mov.edits()
        .iter()
        .find(|edit| edit.entity_index == entity_index && edit.to_value.is_some())
}

pub(crate) fn scalar_group_move_strength<S>(mov: &CompoundScalarMove<'_, S>, _solution: &S) -> i64
where
    S: PlanningSolution,
{
    mov.construction_value_order_key().unwrap_or(0)
}
