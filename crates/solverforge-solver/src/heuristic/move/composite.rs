//! SequentialCompositeMove - applies two owned moves in sequence.
//!
//! The composite owns both child moves, its affected entities and its tabu
//! signature in one heap allocation, the single allocation the composite
//! always made. The indirection is required: the runtime's move union contains
//! this composite of itself, so the children cannot be stored inline. Keeping
//! the pair's metadata in the same allocation keeps the composite no larger
//! than a pointer and two scalars, so the union it sits in is sized by its
//! largest leaf move.

use std::borrow::Cow;
use std::fmt::Debug;
use std::marker::PhantomData;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::stats::CandidateTraceIdentity;

use super::{Move, MoveAffectedEntity, MoveTabuSignature};

mod nested;
mod preview;
pub(crate) use nested::Nested;

// Each nested scope owns its typed undo and restores its own parent, even
// when the inspection returns an error. Capture the mark before any lazy
// score initialization needed by the trial.
#[inline]
pub(crate) fn with_preview<S: PlanningSolution, D: Director<S>, M: Move<S>, T>(
    director: &mut D,
    mark: solverforge_scoring::DirectorScoreState<S::Score>,
    mov: &M,
    inspect: impl FnOnce(&mut D, &M::Undo) -> T,
) -> T {
    let undo = mov.do_move(director);
    with_applied_preview(director, mark, |d, u| mov.undo_move(d, u), undo, inspect)
}

pub(crate) fn with_applied_preview<S: PlanningSolution, D: Director<S>, U, T>(
    director: &mut D,
    mark: solverforge_scoring::DirectorScoreState<S::Score>,
    rollback: impl FnOnce(&mut D, U),
    undo: U,
    inspect: impl FnOnce(&mut D, &U) -> T,
) -> T {
    let result = inspect(director, &undo);
    rollback(director, undo);
    director.restore_score_state(mark);
    result
}

pub(crate) use preview::SequentialPreviewDirector;

/// A cached sequential composite that owns both child moves.
///
/// This keeps cartesian selector output valid even after the selector is
/// reused or dropped.
pub(crate) struct SequentialCompositeMove<S, M> {
    parts: Box<SequentialParts<M>>,
    descriptor_index: usize,
    require_hard_improvement: bool,
    _phantom: PhantomData<fn() -> S>,
}

struct SequentialParts<M> {
    moves: [M; 2],
    entity_indices: SmallVec<[usize; 8]>,
    tabu_signature: Option<MoveTabuSignature>,
}

impl<S, M> SequentialCompositeMove<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    pub(crate) fn new(
        first: M,
        second: M,
        descriptor_index: usize,
        entity_indices: SmallVec<[usize; 8]>,
        tabu_signature: impl Into<Option<MoveTabuSignature>>,
    ) -> Self {
        Self {
            parts: Box::new(SequentialParts {
                moves: [first, second],
                entity_indices,
                tabu_signature: tabu_signature.into(),
            }),
            descriptor_index,
            require_hard_improvement: false,
            _phantom: PhantomData,
        }
    }

    pub(crate) fn with_require_hard_improvement(mut self, require_hard_improvement: bool) -> Self {
        self.require_hard_improvement = require_hard_improvement;
        self
    }

    pub(crate) fn into_moves(self) -> [M; 2] {
        self.parts.moves
    }

    pub(crate) fn children(&self) -> &[M; 2] {
        &self.parts.moves
    }

    fn first_move(&self) -> &M {
        &self.parts.moves[0]
    }

    fn second_move(&self) -> &M {
        &self.parts.moves[1]
    }
}

/// A borrowed view of two moves applied in sequence, as a cursor lends one
/// without materializing a composite move.
pub struct SequentialCompositeMoveRef<'a, S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    nested: Option<Nested<'a, S, M>>,
    first: &'a M,
    second: &'a M,
    descriptor_index: usize,
    entity_indices: &'a [usize],
    variable_name: &'a str,
    tabu_signature: Option<&'a MoveTabuSignature>,
    require_hard_improvement: bool,
    _phantom: PhantomData<fn() -> S>,
}

impl<S, M> Debug for SequentialCompositeMoveRef<'_, S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SequentialCompositeMoveRef")
            .field("descriptor_index", &self.descriptor_index)
            .field("variable_name", &self.variable_name)
            .field("entity_indices", &self.entity_indices)
            .finish()
    }
}

impl<'a, S, M> SequentialCompositeMoveRef<'a, S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    /// Builds the view from both moves and the composite's identity: scope,
    /// affected entities, tabu signature and hard-improvement requirement.
    pub fn new(
        first: &'a M,
        second: &'a M,
        descriptor_index: usize,
        entity_indices: &'a [usize],
        variable_name: &'a str,
        tabu_signature: &'a MoveTabuSignature,
        require_hard_improvement: bool,
    ) -> Self {
        Self::from_parts(
            first,
            second,
            descriptor_index,
            entity_indices,
            variable_name,
            Some(tabu_signature),
            require_hard_improvement,
        )
    }

    pub(crate) fn from_parts(
        first: &'a M,
        second: &'a M,
        descriptor_index: usize,
        entity_indices: &'a [usize],
        variable_name: &'a str,
        tabu_signature: Option<&'a MoveTabuSignature>,
        require_hard_improvement: bool,
    ) -> Self {
        Self {
            nested: None,
            first,
            second,
            descriptor_index,
            entity_indices,
            variable_name,
            tabu_signature,
            require_hard_improvement,
            _phantom: PhantomData,
        }
    }

    /// The move applied first.
    pub fn first(&self) -> &'a M {
        self.first
    }

    /// The move applied second.
    pub fn second(&self) -> &'a M {
        self.second
    }
}

impl<S, M> Move<S> for SequentialCompositeMoveRef<'_, S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    type Undo = (M::Undo, M::Undo);

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        if self.nested.is_some() {
            let mut d = SequentialPreviewDirector::from_director(score_director);
            return self.is_doable_with_working_preview(&mut d);
        }
        if !self.first.is_doable(score_director) {
            return false;
        }

        let mut preview = SequentialPreviewDirector::from_director(score_director);
        let _ = self.first.do_move(&mut preview);
        self.second.is_doable(&preview)
    }

    /// Live-director working preview: left applied and undone on the caller's
    /// director, right checked against the previewed state, score state
    /// restored before returning. No solution clone.
    fn is_doable_with_working_preview<D: Director<S>>(&self, score_director: &mut D) -> bool {
        let mark = score_director.snapshot_score_state();
        let ok = self.check_side(0, score_director);
        if !ok {
            return false;
        }
        let left = self.apply_side(0, score_director, |m, d| Some(m.do_move(d)));
        let ok = self.check_side(1, score_director);
        self.undo_side(0, score_director, left, |m, d, u| m.undo_move(d, u));
        score_director.restore_score_state(mark);
        ok
    }
    fn do_move<D: Director<S>>(&self, d: &mut D) -> Self::Undo {
        let mut apply = |i| self.apply_side(i, d, |m, d| Some(m.do_move(d)));
        (apply(0), apply(1))
    }
    fn undo_move<D: Director<S>>(&self, d: &mut D, u: Self::Undo) {
        self.undo_side(1, d, u.1, |m, d, u| m.undo_move(d, u));
        self.undo_side(0, d, u.0, |m, d, u| m.undo_move(d, u));
    }

    fn descriptor_index(&self) -> usize {
        self.descriptor_index
    }

    fn entity_indices(&self) -> &[usize] {
        self.entity_indices
    }

    fn variable_name(&self) -> &str {
        self.variable_name
    }

    fn requires_hard_improvement(&self) -> bool {
        self.require_hard_improvement
            || self.nested.as_ref().is_some_and(|n| {
                n.leaves
                    .iter()
                    .any(|(i, _)| self.at(*i).requires_hard_improvement())
            })
            || self.first.requires_hard_improvement()
            || self.second.requires_hard_improvement()
    }

    fn requires_score_improvement(&self) -> bool {
        if let Some(n) = &self.nested {
            return n
                .leaves
                .iter()
                .any(|(i, _)| self.at(*i).requires_score_improvement());
        }
        self.first.requires_score_improvement() || self.second.requires_score_improvement()
    }

    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        self.nested.is_none()
            && self.first.left_solution_unchanged(&undo.0)
            && self.second.left_solution_unchanged(&undo.1)
    }

    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
        self.nested.is_none()
            && self.first.left_lists_reversed(&undo.0, score_director)
            && self.second.left_lists_reversed(&undo.1, score_director)
    }

    fn tabu_signature<D: Director<S>>(&self, _score_director: &D) -> Cow<'_, MoveTabuSignature> {
        Cow::Borrowed(
            self.tabu_signature
                .expect("cursor was opened without tabu metadata"),
        )
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        if let Some(n) = &self.nested {
            return n.identity();
        }
        Some(CandidateTraceIdentity::composite(
            "sequential_composite",
            [
                self.first.candidate_trace_identity()?,
                self.second.candidate_trace_identity()?,
            ],
        ))
    }

    fn for_each_affected_entity<V: FnMut(MoveAffectedEntity<'_>)>(&self, visitor: &mut V) {
        if let Some(n) = &self.nested {
            for (i, _) in n.leaves {
                let m = self.at(*i);
                m.for_each_affected_entity(visitor);
            }
            return;
        }
        self.first.for_each_affected_entity(visitor);
        self.second.for_each_affected_entity(visitor);
    }
}

impl<S, M> Debug for SequentialCompositeMove<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SequentialCompositeMove")
            .field("descriptor_index", &self.descriptor_index)
            .field("variable_name", &self.variable_name())
            .field("entity_indices", &self.parts.entity_indices)
            .finish()
    }
}

impl<S, M> Move<S> for SequentialCompositeMove<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    type Undo = (M::Undo, M::Undo);

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        let first = self.first_move();
        if !first.is_doable(score_director) {
            return false;
        }

        let mut preview = SequentialPreviewDirector::from_director(score_director);
        let _ = first.do_move(&mut preview);
        self.second_move().is_doable(&preview)
    }

    /// Live-director working preview; see `SequentialCompositeMoveRef`'s
    /// override for the transaction shape.
    fn is_doable_with_working_preview<D: Director<S>>(&self, score_director: &mut D) -> bool {
        let first = self.first_move();
        if !first.is_doable_with_working_preview(score_director) {
            return false;
        }
        let score_state = score_director.snapshot_score_state();
        with_preview(score_director, score_state, first, |d, _| {
            self.second_move().is_doable_with_working_preview(d)
        })
    }

    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
        let first = self.first_move().do_move(score_director);
        let second = self.second_move().do_move(score_director);
        (first, second)
    }

    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
        self.second_move().undo_move(score_director, undo.1);
        self.first_move().undo_move(score_director, undo.0);
    }

    fn descriptor_index(&self) -> usize {
        self.descriptor_index
    }

    fn entity_indices(&self) -> &[usize] {
        &self.parts.entity_indices
    }

    fn for_each_affected_entity<V: FnMut(MoveAffectedEntity<'_>)>(&self, visitor: &mut V) {
        self.first_move().for_each_affected_entity(visitor);
        self.second_move().for_each_affected_entity(visitor);
    }

    fn variable_name(&self) -> &str {
        let first = self.first_move().variable_name();
        if first == self.second_move().variable_name() {
            first
        } else {
            "cartesian_product"
        }
    }

    fn requires_hard_improvement(&self) -> bool {
        self.require_hard_improvement
            || self.first_move().requires_hard_improvement()
            || self.second_move().requires_hard_improvement()
    }

    fn requires_score_improvement(&self) -> bool {
        self.first_move().requires_score_improvement()
            || self.second_move().requires_score_improvement()
    }

    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        self.first_move().left_solution_unchanged(&undo.0)
            && self.second_move().left_solution_unchanged(&undo.1)
    }

    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
        self.first_move()
            .left_lists_reversed(&undo.0, score_director)
            && self
                .second_move()
                .left_lists_reversed(&undo.1, score_director)
    }

    fn tabu_signature<D: Director<S>>(&self, _score_director: &D) -> Cow<'_, MoveTabuSignature> {
        Cow::Borrowed(
            self.parts
                .tabu_signature
                .as_ref()
                .expect("cursor was opened without tabu metadata"),
        )
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        Some(CandidateTraceIdentity::composite(
            "sequential_composite",
            [
                self.first_move().candidate_trace_identity()?,
                self.second_move().candidate_trace_identity()?,
            ],
        ))
    }
}
