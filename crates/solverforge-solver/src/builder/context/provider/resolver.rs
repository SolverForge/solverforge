use std::collections::HashSet;
use std::sync::Arc;

use super::super::{RuntimeScalarEdit, RuntimeScalarSlot, RuntimeScalarSlotId};
use super::types::ProviderCandidateReason;
use super::{
    ProviderNormalizationState, ProviderReasonArena, ProviderResolutionError, RawProviderCandidate,
    RawProviderEdit, ResolvedProviderCandidate,
};
use crate::{RepairCandidate, ScalarCandidate, ScalarEdit};

fn entity_class<S>(slot: &RuntimeScalarSlot<S>) -> &'static str {
    match slot {
        RuntimeScalarSlot::Static(slot) => slot.entity_type_name,
        RuntimeScalarSlot::Dynamic(slot) => slot.entity_type_name,
    }
}

trait ProviderEditAccess {
    fn entity_index(&self) -> usize;
    fn to_value(&self) -> Option<usize>;
}

impl ProviderEditAccess for RawProviderEdit {
    fn entity_index(&self) -> usize {
        self.entity_index
    }

    fn to_value(&self) -> Option<usize> {
        self.to_value
    }
}

impl<S> ProviderEditAccess for ScalarEdit<S> {
    fn entity_index(&self) -> usize {
        self.entity_index()
    }

    fn to_value(&self) -> Option<usize> {
        self.to_value()
    }
}

/// Canonical first-match resolver for raw callback names.
///
/// Slot order is exactly `RuntimeModel.variables()` scalar order. An
/// unqualified edit therefore resolves in the allowed model universe rather
/// than by scanning mutable host schema state.
#[derive(Debug)]
pub(crate) struct RuntimeProviderSlotResolver<S> {
    slots: Vec<RuntimeScalarSlot<S>>,
}

impl<S> Clone for RuntimeProviderSlotResolver<S> {
    fn clone(&self) -> Self {
        Self {
            slots: self.slots.clone(),
        }
    }
}

impl<S> RuntimeProviderSlotResolver<S> {
    pub(crate) fn new(slots: Vec<RuntimeScalarSlot<S>>) -> Result<Self, String> {
        let mut seen = HashSet::new();
        for slot in &slots {
            if !seen.insert((slot.descriptor_index(), slot.variable_index())) {
                return Err(format!(
                    "runtime provider registry has duplicate scalar slot {}.{}",
                    entity_class(slot),
                    slot.variable_name()
                ));
            }
        }
        Ok(Self { slots })
    }

    #[cfg(test)]
    pub(super) fn slot(&self, index: usize) -> &RuntimeScalarSlot<S> {
        &self.slots[index]
    }

    fn resolve_raw_index(
        &self,
        edit: &RawProviderEdit,
        allowed_slots: &[RuntimeScalarSlotId],
    ) -> Result<usize, ProviderResolutionError> {
        let matches = |slot: &RuntimeScalarSlot<S>| {
            edit.entity_class
                .as_deref()
                .is_none_or(|entity| entity == entity_class(slot))
                && edit.variable_name.as_ref() == slot.variable_name()
        };
        let Some(first_matching_index) = self.slots.iter().position(matches) else {
            return Err(ProviderResolutionError::UnknownSlot {
                entity_class: edit.entity_class.clone(),
                variable_name: Arc::clone(&edit.variable_name),
            });
        };
        let is_allowed = |slot: &RuntimeScalarSlot<S>| {
            allowed_slots.iter().any(|candidate| {
                candidate.descriptor_index == slot.descriptor_index()
                    && candidate.variable_index == slot.variable_index()
            })
        };
        let Some(index) = self
            .slots
            .iter()
            .position(|slot| matches(slot) && is_allowed(slot))
        else {
            let id = self.slots[first_matching_index].id();
            return Err(ProviderResolutionError::SlotOutsideSelector {
                entity_class: id.entity_class,
                variable_name: id.variable_name,
            });
        };
        Ok(index)
    }

    fn resolve_static_index(
        &self,
        edit: &ScalarEdit<S>,
        allowed_slots: &[RuntimeScalarSlotId],
    ) -> Result<usize, ProviderResolutionError> {
        let matches = |slot: &RuntimeScalarSlot<S>| {
            slot.descriptor_index() == edit.descriptor_index()
                && slot.variable_name() == edit.variable_name()
        };
        let Some(first_matching_index) = self.slots.iter().position(matches) else {
            return Err(ProviderResolutionError::UnknownSlot {
                entity_class: None,
                variable_name: Arc::from(edit.variable_name()),
            });
        };
        let is_allowed = |slot: &RuntimeScalarSlot<S>| {
            allowed_slots.iter().any(|candidate| {
                candidate.descriptor_index == slot.descriptor_index()
                    && candidate.variable_index == slot.variable_index()
            })
        };
        let Some(index) = self
            .slots
            .iter()
            .position(|slot| matches(slot) && is_allowed(slot))
        else {
            let id = self.slots[first_matching_index].id();
            return Err(ProviderResolutionError::SlotOutsideSelector {
                entity_class: id.entity_class,
                variable_name: id.variable_name,
            });
        };
        Ok(index)
    }

    #[cfg(test)]
    pub(crate) fn resolve_and_normalize(
        &self,
        solution: &S,
        candidates: Vec<RawProviderCandidate>,
        allowed_slots: &[RuntimeScalarSlotId],
        reasons: &mut ProviderReasonArena,
    ) -> Result<Vec<ResolvedProviderCandidate<'_, S>>, ProviderResolutionError> {
        self.resolve_and_normalize_with_state(
            solution,
            candidates,
            allowed_slots,
            &mut ProviderNormalizationState::default(),
            reasons,
        )
    }

    /// Resolves raw candidates in returned order while applying deduplication
    /// in the explicit caller-owned scope.
    pub(crate) fn resolve_and_normalize_with_state(
        &self,
        solution: &S,
        candidates: Vec<RawProviderCandidate>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut ProviderNormalizationState,
        reasons: &mut ProviderReasonArena,
    ) -> Result<Vec<ResolvedProviderCandidate<'_, S>>, ProviderResolutionError> {
        self.normalize_candidates(
            solution,
            candidates,
            allowed_slots,
            state,
            reasons,
            |candidate| {
                (
                    ProviderCandidateReason::Host(candidate.reason),
                    candidate.edits,
                )
            },
            |resolver, edit, allowed| resolver.resolve_raw_index(edit, allowed),
        )
    }

    pub(super) fn resolve_static_group_and_normalize_with_state(
        &self,
        solution: &S,
        candidates: Vec<ScalarCandidate<S>>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut ProviderNormalizationState,
        reasons: &mut ProviderReasonArena,
    ) -> Result<Vec<ResolvedProviderCandidate<'_, S>>, ProviderResolutionError> {
        self.normalize_candidates(
            solution,
            candidates,
            allowed_slots,
            state,
            reasons,
            |candidate| {
                (
                    ProviderCandidateReason::Static(candidate.reason()),
                    candidate.into_edits(),
                )
            },
            |resolver, edit, allowed| resolver.resolve_static_index(edit, allowed),
        )
    }

    pub(super) fn resolve_static_repair_and_normalize_with_state(
        &self,
        solution: &S,
        candidates: Vec<RepairCandidate<S>>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut ProviderNormalizationState,
        reasons: &mut ProviderReasonArena,
    ) -> Result<Vec<ResolvedProviderCandidate<'_, S>>, ProviderResolutionError> {
        self.normalize_candidates(
            solution,
            candidates,
            allowed_slots,
            state,
            reasons,
            |candidate| {
                (
                    ProviderCandidateReason::Static(candidate.reason()),
                    candidate.into_edits(),
                )
            },
            |resolver, edit, allowed| resolver.resolve_static_index(edit, allowed),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn normalize_candidates<C, E, Split, Resolve>(
        &self,
        solution: &S,
        candidates: Vec<C>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut ProviderNormalizationState,
        reasons: &mut ProviderReasonArena,
        mut split: Split,
        mut resolve: Resolve,
    ) -> Result<Vec<ResolvedProviderCandidate<'_, S>>, ProviderResolutionError>
    where
        E: ProviderEditAccess,
        Split: FnMut(C) -> (ProviderCandidateReason, Vec<E>),
        Resolve: FnMut(
            &RuntimeProviderSlotResolver<S>,
            &E,
            &[RuntimeScalarSlotId],
        ) -> Result<usize, ProviderResolutionError>,
    {
        let mut normalized = Vec::new();
        for candidate in candidates {
            let (reason, candidate_edits) = split(candidate);
            if candidate_edits.is_empty() {
                state.illegal_filtered += 1;
                continue;
            }
            let mut edits = Vec::with_capacity(candidate_edits.len());
            let mut seen_targets = HashSet::new();
            let mut duplicate_target = false;
            for edit in candidate_edits {
                let slot_index = resolve(self, &edit, allowed_slots)?;
                let slot = &self.slots[slot_index];
                // Resolve every edit to its frozen numeric target before
                // duplicate testing. Raw host aliases can therefore never
                // bypass the same-target rule.
                if !seen_targets.insert((
                    slot.descriptor_index(),
                    slot.variable_index(),
                    edit.entity_index(),
                )) {
                    duplicate_target = true;
                    break;
                }
                let entity_index = edit.entity_index();
                let to_value = edit.to_value();
                if entity_index >= slot.entity_count(solution) {
                    let id = slot.id();
                    return Err(ProviderResolutionError::EntityIndexOutOfBounds {
                        entity_class: id.entity_class,
                        variable_name: id.variable_name,
                        entity_index,
                    });
                }
                if !slot.value_is_legal(solution, entity_index, to_value) {
                    let id = slot.id();
                    return Err(ProviderResolutionError::IllegalValue {
                        entity_class: id.entity_class,
                        variable_name: id.variable_name,
                        entity_index,
                        to_value,
                    });
                }
                edits.push(RuntimeScalarEdit {
                    slot,
                    entity_index,
                    to_value,
                });
            }
            if duplicate_target {
                state.illegal_filtered += 1;
                continue;
            }
            let dedup_edits = edits
                .iter()
                .map(|edit| {
                    (
                        edit.descriptor_index(),
                        edit.variable_index(),
                        edit.entity_index,
                        edit.to_value,
                    )
                })
                .collect::<Vec<_>>();
            let reason = reasons.intern_candidate(reason);
            if !state.seen_candidates.insert((reason, dedup_edits)) {
                state.duplicate_filtered += 1;
                continue;
            }
            normalized.push(ResolvedProviderCandidate { reason, edits });
        }
        Ok(normalized)
    }
}
