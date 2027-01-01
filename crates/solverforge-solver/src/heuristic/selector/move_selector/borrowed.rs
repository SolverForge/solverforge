use crate::heuristic::r#move::list_kernel::{RepairBudget, RuinUndo};
impl<S, M> Move<S> for &M
where
    S: PlanningSolution,
    M: Move<S> + ?Sized,
{
    type Undo = M::Undo;

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        (**self).is_doable(score_director)
    }

    fn is_doable_with_working_preview<D: Director<S>>(&self, score_director: &mut D) -> bool {
        (**self).is_doable_with_working_preview(score_director)
    }

    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
        (**self).do_move(score_director)
    }

    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
        (**self).undo_move(score_director, undo);
    }

    fn descriptor_index(&self) -> usize {
        (**self).descriptor_index()
    }

    fn entity_indices(&self) -> &[usize] {
        (**self).entity_indices()
    }

    fn variable_name(&self) -> &str {
        (**self).variable_name()
    }

    fn telemetry_label(&self) -> &'static str {
        (**self).telemetry_label()
    }

    fn requires_hard_improvement(&self) -> bool {
        (**self).requires_hard_improvement()
    }

    fn requires_score_improvement(&self) -> bool {
        (**self).requires_score_improvement()
    }

    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        (**self).left_solution_unchanged(undo)
    }

    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
        (**self).left_lists_reversed(undo, score_director)
    }

    fn tabu_signature<D: Director<S>>(
        &self,
        score_director: &D,
    ) -> Cow<'_, crate::heuristic::r#move::MoveTabuSignature> {
        (**self).tabu_signature(score_director)
    }

    fn candidate_trace_identity(&self) -> Option<crate::stats::CandidateTraceIdentity> {
        (**self).candidate_trace_identity()
    }

    fn for_each_affected_entity<V: FnMut(crate::heuristic::r#move::MoveAffectedEntity<'_>)>(
        &self,
        visitor: &mut V,
    ) {
        (**self).for_each_affected_entity(visitor);
    }
}

/// A live candidate lent by a [`MoveCursor`].
pub enum MoveCandidateRef<'a, S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    /// A single stored move.
    Borrowed(&'a M),
    /// Two stored moves applied in sequence.
    Sequential(SequentialCompositeMoveRef<'a, S, M>),
}

/// Undo data of a [`MoveCandidateRef`], matching its shape.
pub enum MoveCandidateUndo<U> {
    /// Undo data of a single move.
    Borrowed(U),
    /// Undo data of both moves of a sequential candidate.
    Sequential {
        /// Undo data of the first move.
        first: U,
        /// Undo data of the second move.
        second: U,
    },
}

/// Stable identity of a candidate within one cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CandidateId(usize);

impl CandidateId {
    /// Wraps a cursor-local index.
    pub fn new(index: usize) -> Self {
        Self(index)
    }

    /// The cursor-local index.
    pub fn index(self) -> usize {
        self.0
    }
}

impl<S, M> Debug for MoveCandidateRef<'_, S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Borrowed(_) => write!(f, "MoveCandidateRef::Borrowed(..)"),
            Self::Sequential(mov) => write!(f, "MoveCandidateRef::Sequential({mov:?})"),
        }
    }
}

impl<S, M> Move<S> for MoveCandidateRef<'_, S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    type Undo = MoveCandidateUndo<M::Undo>;

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        match self {
            Self::Borrowed(mov) => mov.is_doable(score_director),
            Self::Sequential(mov) => mov.is_doable(score_director),
        }
    }

    fn is_doable_with_working_preview<D: Director<S>>(&self, score_director: &mut D) -> bool {
        match self {
            Self::Borrowed(mov) => mov.is_doable_with_working_preview(score_director),
            Self::Sequential(mov) => mov.is_doable_with_working_preview(score_director),
        }
    }

    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
        match self {
            Self::Borrowed(mov) => MoveCandidateUndo::Borrowed(mov.do_move(score_director)),
            Self::Sequential(mov) => {
                let (first, second) = mov.do_move(score_director);
                MoveCandidateUndo::Sequential { first, second }
            }
        }
    }

    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
        match (self, undo) {
            (Self::Borrowed(mov), MoveCandidateUndo::Borrowed(undo)) => {
                mov.undo_move(score_director, undo);
            }
            (Self::Sequential(mov), MoveCandidateUndo::Sequential { first, second }) => {
                mov.undo_move(score_director, (first, second));
            }
            _ => panic!("move candidate undo shape must match candidate shape"),
        }
    }

    fn descriptor_index(&self) -> usize {
        match self {
            Self::Borrowed(mov) => mov.descriptor_index(),
            Self::Sequential(mov) => mov.descriptor_index(),
        }
    }

    fn entity_indices(&self) -> &[usize] {
        match self {
            Self::Borrowed(mov) => mov.entity_indices(),
            Self::Sequential(mov) => mov.entity_indices(),
        }
    }

    fn variable_name(&self) -> &str {
        match self {
            Self::Borrowed(mov) => mov.variable_name(),
            Self::Sequential(mov) => mov.variable_name(),
        }
    }

    fn candidate_trace_identity(&self) -> Option<crate::stats::CandidateTraceIdentity> {
        match self {
            Self::Borrowed(mov) => mov.candidate_trace_identity(),
            Self::Sequential(mov) => mov.candidate_trace_identity(),
        }
    }

    fn telemetry_label(&self) -> &'static str {
        match self {
            Self::Borrowed(mov) => mov.telemetry_label(),
            Self::Sequential(mov) => mov.telemetry_label(),
        }
    }

    fn requires_hard_improvement(&self) -> bool {
        match self {
            Self::Borrowed(mov) => mov.requires_hard_improvement(),
            Self::Sequential(mov) => mov.requires_hard_improvement(),
        }
    }

    fn requires_score_improvement(&self) -> bool {
        match self {
            Self::Borrowed(mov) => mov.requires_score_improvement(),
            Self::Sequential(mov) => mov.requires_score_improvement(),
        }
    }

    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        match (self, undo) {
            (Self::Borrowed(mov), MoveCandidateUndo::Borrowed(undo)) => {
                mov.left_solution_unchanged(undo)
            }
            (Self::Sequential(mov), MoveCandidateUndo::Sequential { first, second }) => {
                !mov.is_nested()
                    && mov.first().left_solution_unchanged(first)
                    && mov.second().left_solution_unchanged(second)
            }
            _ => panic!("move candidate undo shape must match candidate shape"),
        }
    }

    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
        match (self, undo) {
            (Self::Borrowed(mov), MoveCandidateUndo::Borrowed(undo)) => {
                mov.left_lists_reversed(undo, score_director)
            }
            (Self::Sequential(mov), MoveCandidateUndo::Sequential { first, second }) => {
                !mov.is_nested()
                    && mov.first().left_lists_reversed(first, score_director)
                    && mov.second().left_lists_reversed(second, score_director)
            }
            _ => panic!("move candidate undo shape must match candidate shape"),
        }
    }

    fn tabu_signature<D: Director<S>>(
        &self,
        score_director: &D,
    ) -> Cow<'_, crate::heuristic::r#move::MoveTabuSignature> {
        match self {
            Self::Borrowed(mov) => mov.tabu_signature(score_director),
            Self::Sequential(mov) => mov.tabu_signature(score_director),
        }
    }

    fn for_each_affected_entity<V: FnMut(crate::heuristic::r#move::MoveAffectedEntity<'_>)>(
        &self,
        visitor: &mut V,
    ) {
        match self {
            Self::Borrowed(mov) => mov.for_each_affected_entity(visitor),
            Self::Sequential(mov) => mov.for_each_affected_entity(visitor),
        }
    }
}

/// Incremental, cursor-owned candidate storage for a single neighborhood.
///
/// `next_candidate()` constructs or discovers at most the next candidate and
/// returns a stable ID. A consumer may stop at any time: dropping the cursor
/// must release all retained candidates and any unconsumed source state without
/// requiring the remaining neighborhood to be enumerated. Implementations must
/// not rely on full exhaustion for correctness, callback delivery, or cleanup.
///
/// Candidates remain borrowable until they are released or transferred. The
/// selected candidate is consumed exactly once through `take_candidate()` or
/// `apply_owned_candidate()`; unselected live candidates remain cursor-owned.
pub trait MoveCursor<S: PlanningSolution, M: Move<S>> {
    /// Pulls the next candidate against the caller's live working solution.
    ///
    /// The solution is lent for the duration of the pull only. Cursors own no
    /// solution state: everything derived at open is plain data (indexes,
    /// coordinates, seeds), so a commit between pulls invalidates nothing the
    /// cursor retains and the next pull always sees current state.
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId>;

    /// Pulls the next candidate while lending the live director.
    ///
    /// Composite cursors that must preview a child (apply, shadow, check,
    /// undo) do so on the caller's director instead of a cloned preview
    /// solution. The default simply forwards to [`MoveCursor::next_candidate`]
    /// with `director.working_solution()`; cursors that never mutate keep
    /// paying nothing.
    fn next_candidate_with_director<D: Director<S>>(
        &mut self,
        director: &mut D,
    ) -> Option<CandidateId> {
        self.next_candidate(director.working_solution())
    }

    /// Pulls the next candidate while allowing expensive cursor implementations
    /// to observe solve control between units of generation work. A `None`
    /// result may mean either exhaustion or requested interruption, so callers
    /// must recheck the same control signal before resolving an exhausted scan.
    fn next_candidate_with_control<ShouldStop>(
        &mut self,
        solution: &S,
        should_stop: &mut ShouldStop,
    ) -> Option<CandidateId>
    where
        ShouldStop: FnMut() -> bool,
    {
        if should_stop() {
            None
        } else {
            self.next_candidate(solution)
        }
    }

    /// Lends the live candidate `id`; `None` once it was taken or released.
    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, M>>;

    /// Transfers ownership of candidate `id` out of the cursor; `id` must be
    /// live.
    fn take_candidate(&mut self, id: CandidateId) -> M;

    /// Pulls the next candidate and takes ownership of it.
    fn next_owned_candidate(&mut self, solution: &S) -> Option<M> {
        let id = self.next_candidate(solution)?;
        Some(self.take_candidate(id))
    }

    /// Pulls candidates until `predicate` accepts one and takes it, releasing
    /// the rejected ones.
    fn next_owned_candidate_matching(
        &mut self,
        solution: &S,
        predicate: for<'a> fn(MoveCandidateRef<'a, S, M>) -> bool,
    ) -> Option<M> {
        loop {
            let id = self.next_candidate(solution)?;
            let candidate = self
                .candidate(id)
                .expect("newly generated cursor candidate must remain live");
            let accepted = predicate(candidate);
            if accepted {
                return Some(self.take_candidate(id));
            }
            assert!(self.release_candidate(id));
        }
    }

    /// Pulls candidates until `inspect` returns metadata for one and takes it
    /// with that metadata, releasing the rejected ones.
    fn next_owned_candidate_inspected<T, F>(
        &mut self,
        solution: &S,
        mut inspect: F,
    ) -> Option<(M, T)>
    where
        F: for<'a> FnMut(MoveCandidateRef<'a, S, M>) -> Option<T>,
    {
        loop {
            let id = self.next_candidate(solution)?;
            let candidate = self
                .candidate(id)
                .expect("newly generated cursor candidate must remain live");
            if let Some(metadata) = inspect(candidate) {
                return Some((self.take_candidate(id), metadata));
            }
            assert!(self.release_candidate(id));
        }
    }

    /// Takes candidate `id` and applies it to the working solution.
    fn apply_owned_candidate<D: Director<S>>(&mut self, id: CandidateId, score_director: &mut D) {
        let mov = self.take_candidate(id);
        mov.do_move(score_director);
    }

    /// Drops candidate `id`; returns whether it was live.
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        if self.candidate(id).is_none() {
            return false;
        }
        drop(self.take_candidate(id));
        true
    }

    /// Index of the child selector that produced `id`; `None` for cursors
    /// without child selectors.
    fn selector_index(&self, _id: CandidateId) -> Option<usize> {
        None
    }
}

/// A cursor whose next pull lends the live working director plus one
/// explicitly owned execution resource.
///
/// Ordinary selectors use [`MoveCursor`] directly. Runtime provider cursors
/// need a solve-owned reason arena only at the instant a reachable child is
/// pulled, however; retaining that arena in a leaf or hiding it behind
/// interior mutability would break lazy callback delivery and resource
/// ownership. Recursive composition therefore uses this private companion
/// contract and lends the live solution and its resource only to the child
/// selected by the canonical union scheduler.
///
/// The trait is not re-exported, so code outside the crate cannot name or
/// implement it; it is reachable only as the bound of the local-search
/// cursor source behind `local_search`.
pub trait ResourceMoveCursor<S: PlanningSolution, M: Move<S>, Resources> {
    /// Resolves the owned winning interval before effects or replay.
    fn select_prefix(_mov: &mut M, _end: usize) {
        unreachable!("cursor does not produce interval trials")
    }
    /// Whether this move is a grouped interval awaiting scoring.
    fn is_interval(_mov: &M) -> bool {
        false
    }
    /// Scores legal interval ends and restores the working solution.
    fn trial_interval<D: Director<S>, F: Fn() -> bool>(
        _mov: &M,
        _director: &mut D,
        _budget: &mut RepairBudget<'_, F>,
    ) -> Option<(S::Score, usize)> {
        unreachable!("cursor does not produce interval trials")
    }
    /// Whether this trial requires a variable number of score calculations.
    fn is_repair(_mov: &M) -> bool {
        false
    }
    /// Checks legality with the same stop decision as the trial.
    fn trial_doable<D: Director<S>, F: Fn() -> bool>(
        mov: &M,
        director: &mut D,
        _budget: &mut RepairBudget<'_, F>,
    ) -> bool {
        mov.is_doable_with_working_preview(director)
    }
    /// Trials a move with evaluator-owned repair control.
    fn trial<D: Director<S>, F: Fn() -> bool>(
        mov: &M,
        director: &mut D,
        _budget: &mut RepairBudget<'_, F>,
    ) -> M::Undo {
        mov.do_move(director)
    }

    /// Restores the trial before transferring its placements to the evaluator.
    fn undo_trial<D: Director<S>>(
        mov: &M,
        director: &mut D,
        undo: M::Undo,
        _retained: &mut Option<RuinUndo>,
    ) {
        mov.undo_move(director, undo);
    }

    /// Applies a retained repair without entering placement search again.
    fn replay<D: Director<S>>(_mov: &M, _steps: &RuinUndo, _director: &mut D) {
        unreachable!("cursor does not produce repair records")
    }

    /// Discovers the next candidate, lending `resources` to the child that
    /// produces it; `None` once the stream is exhausted.
    fn next_candidate_with_resources<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut Resources,
    ) -> Option<CandidateId>;

    /// Pulls with phase-owned work accounting. Ordinary selectors have no compiled choices.
    fn pull_observed<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut Resources,
        _work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        self.next_candidate_with_resources(director, resources)
    }

    /// Borrows the live candidate `id`.
    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, M>>;

    /// Takes ownership of candidate `id`.
    fn take_candidate(&mut self, id: CandidateId) -> M;

    /// Applies candidate `id` to `score_director` by ownership.
    fn apply_owned_candidate<D: Director<S>>(&mut self, id: CandidateId, score_director: &mut D);

    /// Drops candidate `id`; `false` when it was not live.
    fn release_candidate(&mut self, id: CandidateId) -> bool;

    /// Index of the child selector that produced `id`.
    fn selector_index(&self, id: CandidateId) -> Option<usize>;
}
