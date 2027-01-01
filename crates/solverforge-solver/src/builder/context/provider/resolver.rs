use smallvec::SmallVec;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::Arc;

use super::super::{
    scalar_access::ScalarSlotRef, ProviderStorage, RuntimeScalarEdit, RuntimeScalarSlotId,
    VariableSlot,
};
use super::types::ProviderCandidateReason;
use super::{
    ProviderNormalizationState, ProviderReasonArena, ProviderResolutionError, RawProviderCandidate,
    RawProviderEdit, ResolvedProviderCandidate,
};
use crate::{RepairCandidate, ScalarCandidate, ScalarEdit};

fn entity_class<S>(slot: &ScalarSlotRef<'_, S>) -> &'static str {
    match slot {
        ScalarSlotRef::Static(slot) => slot.entity_type_name,
        ScalarSlotRef::Dynamic(slot) => slot.entity_type_name,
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

/// Declaration indexes skip list variables without renumbering scalar slots.
#[derive(Clone, Debug)]
pub(crate) struct RuntimeProviderSlotResolver {
    indexes: Vec<usize>,
}

fn scalar<S, V, DM, IDM>(variable: &VariableSlot<S, V, DM, IDM>) -> Option<ScalarSlotRef<'_, S>> {
    match variable {
        VariableSlot::Scalar(slot) => Some(ScalarSlotRef::Static(slot)),
        VariableSlot::DynamicScalar(slot) => Some(ScalarSlotRef::Dynamic(slot)),
        VariableSlot::List(_) | VariableSlot::DynamicList(_) => None,
    }
}

impl RuntimeProviderSlotResolver {
    pub(super) fn new<S, V, DM, IDM>(
        variables: &[VariableSlot<S, V, DM, IDM>],
    ) -> Result<Self, String> {
        let mut seen = HashSet::new();
        let mut indexes = Vec::new();
        for (index, variable) in variables.iter().enumerate() {
            let Some(slot) = scalar(variable) else {
                continue;
            };
            if !seen.insert((slot.descriptor_index(), slot.variable_index())) {
                return Err(format!(
                    "runtime provider registry has duplicate scalar slot {}.{}",
                    entity_class(&slot),
                    slot.variable_name()
                ));
            }
            indexes.push(index);
        }
        Ok(Self { indexes })
    }
}

impl<S, V, DM, IDM> ProviderStorage<S, V, DM, IDM> {
    pub(crate) fn slot(&self, index: usize) -> ScalarSlotRef<'_, S> {
        scalar(&self.variables[index]).expect("frozen scalar declaration")
    }
}
impl<S: 'static, V, DM, IDM> ProviderStorage<S, V, DM, IDM> {
    #[cfg(test)]
    pub(crate) fn frozen_slot(&self, ordinal: usize) -> ScalarSlotRef<'_, S> {
        self.slot(self.registry.resolver().indexes[ordinal])
    }
    fn resolve_index(
        &self,
        allowed: &[RuntimeScalarSlotId],
        matches: impl Fn(&ScalarSlotRef<'_, S>) -> bool,
        unknown: impl FnOnce() -> ProviderResolutionError,
    ) -> Result<usize, ProviderResolutionError> {
        let mut first = None;
        for &index in &self.registry.resolver().indexes {
            let slot = self.slot(index);
            if !matches(&slot) {
                continue;
            }
            if allowed.iter().any(|id| {
                id.descriptor_index == slot.descriptor_index()
                    && id.variable_index == slot.variable_index()
            }) {
                return Ok(index);
            }
            first.get_or_insert(index);
        }
        let id = self.slot(first.ok_or_else(unknown)?).id();
        Err(ProviderResolutionError::SlotOutsideSelector {
            entity_class: id.entity_class.into(),
            variable_name: id.variable_name.into(),
        })
    }

    fn resolve_raw_index(
        &self,
        edit: &RawProviderEdit,
        allowed: &[RuntimeScalarSlotId],
    ) -> Result<usize, ProviderResolutionError> {
        self.resolve_index(
            allowed,
            |slot| {
                edit.entity_class
                    .as_deref()
                    .is_none_or(|entity| entity == entity_class(slot))
                    && edit.variable_name.as_ref() == slot.variable_name()
            },
            || ProviderResolutionError::UnknownSlot {
                entity_class: edit.entity_class.clone(),
                variable_name: Arc::clone(&edit.variable_name),
            },
        )
    }

    fn resolve_static_index(
        &self,
        edit: &ScalarEdit<S>,
        allowed: &[RuntimeScalarSlotId],
    ) -> Result<usize, ProviderResolutionError> {
        self.resolve_index(
            allowed,
            |slot| {
                slot.descriptor_index() == edit.descriptor_index()
                    && slot.variable_name() == edit.variable_name()
            },
            || ProviderResolutionError::UnknownSlot {
                entity_class: None,
                variable_name: Arc::from(edit.variable_name()),
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn resolve_and_normalize(
        &self,
        solution: &S,
        candidates: Vec<RawProviderCandidate>,
        allowed_slots: &[RuntimeScalarSlotId],
        reasons: &mut ProviderReasonArena,
    ) -> Result<Vec<ResolvedProviderCandidate<'_, S>>, ProviderResolutionError> {
        let mut state = NormalizedCandidates::default();
        self.resolve_and_normalize_with_state(
            solution,
            candidates,
            allowed_slots,
            &mut state,
            reasons,
        )?;
        Ok(state.into_candidates())
    }

    /// Resolves raw candidates in returned order while applying deduplication
    /// in the explicit caller-owned scope.
    pub(crate) fn resolve_and_normalize_with_state<'a>(
        &'a self,
        solution: &S,
        candidates: Vec<RawProviderCandidate>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut NormalizedCandidates<'a, S>,
        reasons: &mut ProviderReasonArena,
    ) -> Result<(), ProviderResolutionError> {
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

    pub(super) fn resolve_static_group_and_normalize_with_state<'a>(
        &'a self,
        solution: &S,
        candidates: Vec<ScalarCandidate<S>>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut NormalizedCandidates<'a, S>,
        reasons: &mut ProviderReasonArena,
    ) -> Result<(), ProviderResolutionError> {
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

    pub(super) fn resolve_static_repair_and_normalize_with_state<'a>(
        &'a self,
        solution: &S,
        candidates: Vec<RepairCandidate<S>>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut NormalizedCandidates<'a, S>,
        reasons: &mut ProviderReasonArena,
    ) -> Result<(), ProviderResolutionError> {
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
    fn normalize_candidates<'a, C, E, Split, Resolve>(
        &'a self,
        solution: &S,
        candidates: Vec<C>,
        allowed_slots: &[RuntimeScalarSlotId],
        state: &mut NormalizedCandidates<'a, S>,
        reasons: &mut ProviderReasonArena,
        mut split: Split,
        mut resolve: Resolve,
    ) -> Result<(), ProviderResolutionError>
    where
        E: ProviderEditAccess,
        Split: FnMut(C) -> (ProviderCandidateReason, Vec<E>),
        Resolve: FnMut(&Self, &E, &[RuntimeScalarSlotId]) -> Result<usize, ProviderResolutionError>,
    {
        for candidate in candidates {
            let (reason, candidate_edits) = split(candidate);
            if candidate_edits.is_empty() {
                state.counts.illegal_filtered += 1;
                continue;
            }
            let mut edits = Vec::with_capacity(candidate_edits.len());
            let mut seen_targets = HashSet::new();
            let mut duplicate_target = false;
            for edit in candidate_edits {
                let slot_index = resolve(self, &edit, allowed_slots)?;
                let slot = self.slot(slot_index);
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
                        entity_class: id.entity_class.into(),
                        variable_name: id.variable_name.into(),
                        entity_index,
                    });
                }
                if !slot.value_is_legal(solution, entity_index, to_value) {
                    let id = slot.id();
                    return Err(ProviderResolutionError::IllegalValue {
                        entity_class: id.entity_class.into(),
                        variable_name: id.variable_name.into(),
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
                state.counts.illegal_filtered += 1;
                continue;
            }
            let reason = reasons.intern_candidate(reason);
            state.insert(ResolvedProviderCandidate { reason, edits });
        }
        Ok(())
    }
}

/// One ordered owner per deduplication scope. Native repairs span multiple
/// pulls, including no-ops, so don't transfer edits until the scope closes.
pub(crate) struct NormalizedCandidates<'a, S> {
    pub(crate) counts: ProviderNormalizationState,
    candidates: Vec<ResolvedProviderCandidate<'a, S>>,
    buckets: HashMap<u64, SmallVec<[usize; 1]>>,
}

impl<S> Default for NormalizedCandidates<'_, S> {
    fn default() -> Self {
        Self {
            counts: ProviderNormalizationState::default(),
            candidates: Vec::new(),
            buckets: HashMap::new(),
        }
    }
}

fn coordinate<S>(edit: &RuntimeScalarEdit<'_, S>) -> (usize, usize, usize, Option<usize>) {
    (
        edit.descriptor_index(),
        edit.variable_index(),
        edit.entity_index,
        edit.to_value,
    )
}

impl<'a, S> NormalizedCandidates<'a, S> {
    fn insert(&mut self, candidate: ResolvedProviderCandidate<'a, S>) {
        let mut hash = self.buckets.hasher().build_hasher();
        candidate.reason.hash(&mut hash);
        for edit in &candidate.edits {
            coordinate(edit).hash(&mut hash);
        }
        self.insert_at(hash.finish(), candidate);
    }

    pub(super) fn insert_at(&mut self, hash: u64, candidate: ResolvedProviderCandidate<'a, S>) {
        let bucket = self.buckets.entry(hash).or_default();
        if bucket.iter().any(|&index| {
            let prior = &self.candidates[index];
            prior.reason == candidate.reason
                && prior
                    .edits
                    .iter()
                    .map(coordinate)
                    .eq(candidate.edits.iter().map(coordinate))
        }) {
            self.counts.duplicate_filtered += 1;
            return;
        }
        bucket.push(self.candidates.len());
        self.candidates.push(candidate);
    }

    pub(crate) fn candidates(&self) -> &[ResolvedProviderCandidate<'a, S>] {
        &self.candidates
    }

    pub(crate) fn into_candidates(self) -> Vec<ResolvedProviderCandidate<'a, S>> {
        self.candidates
    }
}
