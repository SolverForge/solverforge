use std::borrow::{Borrow, Cow};
use std::fmt;

use smallvec::smallvec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::builder::context::list_access::ListAccess;
use crate::builder::context::{RuntimeListElement, RuntimeListSlot, RuntimeScalarSlot};
use crate::heuristic::r#move::metadata::{
    encode_option_debug, encode_usize, hash_str, MoveTabuScope,
};
use crate::heuristic::r#move::{Move, MoveTabuSignature};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::stats::{CandidateTraceCoordinate, CandidateTraceIdentity};

/// One scalar candidate over the common typed/dynamic runtime slot carrier.
/// The physical dispatch is limited to the carrier legality distinction: typed
/// candidate providers are authoritative, while dynamic slots retain their
/// backend legality check.
pub(crate) type RuntimeScalarConstructionMove<S> = ScalarMove<RuntimeScalarSlot<S>>;

pub(crate) struct ScalarMove<Slot> {
    slot: Slot,
    entity_index: usize,
    value: usize,
}

impl<Slot> ScalarMove<Slot> {
    pub(super) fn new(slot: Slot, entity_index: usize, value: usize) -> Self {
        Self {
            slot,
            entity_index,
            value,
        }
    }

    pub(super) fn slot(&self) -> &Slot {
        &self.slot
    }

    pub(crate) fn entity_index(&self) -> usize {
        self.entity_index
    }

    pub(crate) fn value(&self) -> usize {
        self.value
    }
}

impl<Slot: fmt::Debug> fmt::Debug for ScalarMove<Slot> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeScalarConstructionMove")
            .field("slot", &self.slot)
            .field("entity_index", &self.entity_index)
            .field("value", &self.value)
            .finish()
    }
}

impl<S, Slot> Move<S> for ScalarMove<Slot>
where
    Slot: Borrow<RuntimeScalarSlot<S>> + Send + Sync + fmt::Debug,
    S: PlanningSolution,
{
    type Undo = Option<usize>;

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        let slot = self.slot.borrow();
        let solution = score_director.working_solution();
        if self.entity_index >= slot.entity_count(solution)
            || slot.current_value(solution, self.entity_index) == Some(self.value)
        {
            return false;
        }
        match slot {
            RuntimeScalarSlot::Static(_) => true,
            RuntimeScalarSlot::Dynamic(_) => {
                slot.value_is_legal(solution, self.entity_index, Some(self.value))
            }
        }
    }

    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
        let slot = self.slot.borrow();
        let previous = slot.current_value(score_director.working_solution(), self.entity_index);
        score_director.before_variable_changed(slot.descriptor_index(), self.entity_index);
        slot.set_value(
            score_director.working_solution_mut(),
            self.entity_index,
            Some(self.value),
        );
        score_director.after_variable_changed(slot.descriptor_index(), self.entity_index);
        previous
    }

    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
        let slot = self.slot.borrow();
        score_director.before_variable_changed(slot.descriptor_index(), self.entity_index);
        slot.set_value(
            score_director.working_solution_mut(),
            self.entity_index,
            undo,
        );
        score_director.after_variable_changed(slot.descriptor_index(), self.entity_index);
    }

    fn descriptor_index(&self) -> usize {
        let slot = self.slot.borrow();
        slot.descriptor_index()
    }

    fn entity_indices(&self) -> &[usize] {
        std::slice::from_ref(&self.entity_index)
    }

    fn variable_name(&self) -> &str {
        let slot = self.slot.borrow();
        slot.variable_name()
    }

    fn telemetry_label(&self) -> &'static str {
        let slot = self.slot.borrow();
        match slot {
            RuntimeScalarSlot::Static(_) => "move",
            RuntimeScalarSlot::Dynamic(_) => "dynamic_scalar_change",
        }
    }

    fn tabu_signature<D: Director<S>>(&self, score_director: &D) -> Cow<'_, MoveTabuSignature> {
        let slot = self.slot.borrow();
        let current = slot.current_value(score_director.working_solution(), self.entity_index);
        let from = encode_option_debug(current.as_ref());
        let to = encode_option_debug(Some(self.value).as_ref());
        let entity = encode_usize(self.entity_index);
        let scope = MoveTabuScope::new(slot.descriptor_index(), slot.variable_name());
        let variable = hash_str(slot.variable_name());
        Cow::Owned(
            MoveTabuSignature::from_identity(
                scope,
                smallvec![
                    encode_usize(slot.descriptor_index()),
                    variable,
                    entity,
                    from,
                    to
                ],
                smallvec![
                    encode_usize(slot.descriptor_index()),
                    variable,
                    entity,
                    to,
                    from
                ],
            )
            .with_entity_tokens([scope.entity_token(entity)])
            .with_destination_value_tokens([scope.value_token(to)]),
        )
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        let slot = self.slot.borrow();
        match slot {
            // Preserve the established descriptor/static trace contract: it
            // has no cross-representation identity rather than inventing one
            // during this refactor.
            RuntimeScalarSlot::Static(_) => None,
            RuntimeScalarSlot::Dynamic(_) => Some(CandidateTraceIdentity::logical_move(
                slot.descriptor_index(),
                slot.variable_name(),
                "scalar_change",
                [
                    CandidateTraceCoordinate::from(self.entity_index),
                    CandidateTraceCoordinate::from(Some(self.value)),
                ],
            )),
        }
    }
}

/// Only coordinates survive scoring. The phase borrows the corresponding
/// source for a trial and gives the winner its payload by value.
#[derive(Debug)]
pub(super) struct Insertion {
    pub(super) source_index: usize,
    pub(super) entity_index: usize,
    pub(super) position: usize,
}

impl<S, V, DM, IDM> super::FrozenRuntimeListConstructionSlot<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn view<'a>(&'a self, at: &'a Insertion) -> InsertionView<'a, S, V, DM, IDM> {
        InsertionView {
            slot: self.slot,
            element: self.source_index.element(at.source_index),
            at,
        }
    }

    pub(super) fn insert<D: Director<S>>(&mut self, at: &Insertion, director: &mut D) {
        let descriptor = self.slot.descriptor_index();
        director.before_variable_changed(descriptor, at.entity_index);
        self.slot.list_insert(
            director.working_solution_mut(),
            at.entity_index,
            at.position,
            self.source_index.take(at.source_index),
        );
        director.after_variable_changed(descriptor, at.entity_index);
    }

    pub(super) fn undo<D: Director<S>>(&mut self, at: &Insertion, director: &mut D) {
        let descriptor = self.slot.descriptor_index();
        director.before_variable_changed(descriptor, at.entity_index);
        let element = self
            .slot
            .list_remove(
                director.working_solution_mut(),
                at.entity_index,
                at.position,
            )
            .expect("trial insertion must be reversible");
        self.source_index.put(at.source_index, element);
        director.after_variable_changed(descriptor, at.entity_index);
    }
}

/// The trace recorder and pinning check borrow Move metadata. This view
/// never owns an executable payload; only the source can supply one.
pub(super) struct InsertionView<'a, S, V, DM, IDM> {
    slot: &'a RuntimeListSlot<S, V, DM, IDM>,
    element: &'a RuntimeListElement<V>,
    at: &'a Insertion,
}

impl<S, V, DM, IDM> fmt::Debug for InsertionView<'_, S, V, DM, IDM>
where
    RuntimeListSlot<S, V, DM, IDM>: fmt::Debug,
    RuntimeListElement<V>: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InsertionView")
            .field("slot", &self.slot)
            .field("source_index", &self.at.source_index)
            .field("element", &self.element)
            .field("entity_index", &self.at.entity_index)
            .field("position", &self.at.position)
            .finish()
    }
}

impl<S, V, DM, IDM> Move<S> for InsertionView<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Undo = std::convert::Infallible;

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        let solution = score_director.working_solution();
        if self.at.entity_index >= self.slot.entity_count(solution)
            || self.at.position > self.slot.list_len(solution, self.at.entity_index)
        {
            return false;
        }
        match self.slot.element_owner(solution, self.element) {
            Ok(None) => true,
            Ok(Some(owner)) => owner == self.at.entity_index,
            Err(_) => false,
        }
    }

    fn do_move<D: Director<S>>(&self, _: &mut D) -> Self::Undo {
        unreachable!("borrowed trace view cannot transfer a source payload")
    }

    fn undo_move<D: Director<S>>(&self, _: &mut D, undo: Self::Undo) {
        match undo {}
    }

    fn descriptor_index(&self) -> usize {
        self.slot.descriptor_index()
    }

    fn entity_indices(&self) -> &[usize] {
        std::slice::from_ref(&self.at.entity_index)
    }

    fn variable_name(&self) -> &str {
        self.slot.variable_name()
    }

    fn telemetry_label(&self) -> &'static str {
        "runtime_list_insertion"
    }

    fn tabu_signature<D: Director<S>>(&self, _score_director: &D) -> Cow<'_, MoveTabuSignature> {
        let scope = MoveTabuScope::new(self.slot.descriptor_index(), self.slot.variable_name());
        let source = encode_usize(self.at.source_index);
        let entity = encode_usize(self.at.entity_index);
        let position = encode_usize(self.at.position);
        let variable = hash_str(self.slot.variable_name());
        let move_id = smallvec![
            encode_usize(self.slot.descriptor_index()),
            variable,
            source,
            entity,
            position
        ];
        Cow::Owned(
            MoveTabuSignature::from_self_undoing_identity(scope, move_id)
                .with_entity_tokens([scope.entity_token(entity)])
                .with_destination_value_tokens([scope.value_token(source)]),
        )
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        Some(CandidateTraceIdentity::logical_move(
            self.slot.descriptor_index(),
            self.slot.variable_name(),
            "list_insertion",
            [self.at.source_index, self.at.entity_index, self.at.position],
        ))
    }
}
