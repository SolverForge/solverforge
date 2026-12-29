use crate::phase::construction::grouped_scalar::ScalarAssignmentState;

pub(crate) struct GroupedScalarSelector<S> {
    group: crate::builder::context::ScalarGroupBinding<S>,
    value_candidate_limit: Option<usize>,
    max_moves_per_step: Option<usize>,
    require_hard_improvement: bool,
}

impl<S> GroupedScalarSelector<S> {
    pub(crate) fn new(
        group: crate::builder::context::ScalarGroupBinding<S>,
        value_candidate_limit: Option<usize>,
        max_moves_per_step: Option<usize>,
        require_hard_improvement: bool,
    ) -> Self {
        let effective_value_candidate_limit =
            value_candidate_limit.or(group.limits.value_candidate_limit);
        let effective_max_moves_per_step = max_moves_per_step.or(group.limits.max_moves_per_step);
        Self {
            group,
            value_candidate_limit: effective_value_candidate_limit,
            max_moves_per_step: effective_max_moves_per_step,
            require_hard_improvement,
        }
    }

    pub(crate) fn family_count(&self) -> usize {
        match self.group.kind {
            crate::builder::ScalarGroupBindingKind::Assignment(_) => {
                crate::phase::construction::grouped_scalar::FAMILY_COUNT
            }
            _ => 0,
        }
    }

    fn effective_max_moves_per_step(&self, solution: &S) -> usize {
        if let Some(max_moves_per_step) = self.max_moves_per_step {
            return max_moves_per_step;
        }
        match &self.group.kind {
            crate::builder::ScalarGroupBindingKind::Assignment(assignment) => {
                let max_rematch_size = self.group.limits.max_rematch_size.unwrap_or(4).max(2);
                assignment
                    .entity_count(solution)
                    .saturating_mul(max_rematch_size)
                    .clamp(256, 4096)
            }
            crate::builder::ScalarGroupBindingKind::Candidates { .. } => 256,
        }
    }

    fn limits(&self, max_moves_per_step: usize) -> crate::builder::context::ScalarGroupLimits {
        crate::builder::context::ScalarGroupLimits {
            value_candidate_limit: self.value_candidate_limit,
            group_candidate_limit: Some(max_moves_per_step),
            max_moves_per_step: Some(max_moves_per_step),
            max_augmenting_depth: self.group.limits.max_augmenting_depth,
            max_rematch_size: self.group.limits.max_rematch_size,
        }
    }
}

impl<S> std::fmt::Debug for GroupedScalarSelector<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupedScalarSelector")
            .field("group_name", &self.group.group_name)
            .field("value_candidate_limit", &self.value_candidate_limit)
            .field("max_moves_per_step", &self.max_moves_per_step)
            .field("require_hard_improvement", &self.require_hard_improvement)
            .finish()
    }
}

pub(crate) struct GroupedScalarCursor<'a, S>
where
    S: PlanningSolution + 'static,
{
    store: CandidateStore<S, CompoundScalarMove<S>>,
    next_index: usize,
    selector: &'a GroupedScalarSelector<S>,
    activation: Option<GroupedScalarActivation>,
    assignment_cursor:
        Option<crate::phase::construction::grouped_scalar::ScalarAssignmentMoveCursor<S>>,
    /* The solve-owned assignment base, kept boxed until activation moves it
    into the assignment cursor, so every leaf cursor carries one pointer for
    it instead of the whole state. */
    pooled_assignment:
        Option<Box<crate::phase::construction::grouped_scalar::ScalarAssignmentState>>,
}

struct GroupedScalarActivation {
    max_moves_per_step: usize,
    context: MoveStreamContext,
}

impl<S: PlanningSolution + 'static> GroupedScalarCursor<'_, S> {
    fn activate(
        &mut self,
        solution: &S,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
        penalties: impl FnOnce(usize, Option<&[usize]>, &mut Vec<usize>) -> usize,
        sequences: impl FnOnce(usize, &mut Vec<solverforge_scoring::SequenceMember>) -> usize,
    ) {
        let Some(activation) = self.activation.take() else {
            return;
        };
        let GroupedScalarActivation {
            max_moves_per_step,
            context,
        } = activation;
        let group = &self.selector.group;
        let require_hard_improvement = self.selector.require_hard_improvement;

        match &group.kind {
            crate::builder::ScalarGroupBindingKind::Assignment(assignment) => {
                let selection_salt = 0xC0A1_E5CE_AAA0_0002 ^ group.group_name.len() as u64;
                let entity_offset = if context.is_canonical() {
                    0
                } else {
                    context
                        .offset_seed(selection_salt)
                        .wrapping_add(context.step_index() as usize)
                };
                let options = crate::phase::construction::grouped_scalar::ScalarAssignmentMoveOptions::for_selector(
                    group.limits,
                    self.selector.value_candidate_limit,
                    max_moves_per_step,
                    entity_offset,
                );
                // Only plain scalar membership is row-local. Metadata callbacks
                // can read unrelated facts or shadows, even for an unchanged value.
                let generation = context.committed_generation;
                let mut visits = 0;
                let mut state = match self.pooled_assignment.take() {
                    Some(mut pooled) if pooled.row_count() == assignment.entity_count(solution) => {
                        if generation.is_none() || pooled.committed_generation != generation {
                            let touched = work
                                .ledger()
                                .filter(|w| w.protect_effects && !assignment.has_membership_hooks())
                                .and_then(|w| {
                                    w.membership.rows(pooled.committed_generation, generation)
                                });
                            let read = |i| {
                                visits += 1;
                                (i, assignment.current_value(solution, i))
                            };
                            if let Some(rows) = touched {
                                let local = rows.iter().filter_map(|&(d, i)| {
                                    (d == assignment.target.descriptor_index).then_some(i)
                                });
                                pooled.refresh_rows(assignment, solution, local.map(read), false);
                            } else {
                                pooled.refresh_rows(
                                    assignment,
                                    solution,
                                    (0..pooled.row_count()).map(read),
                                    false,
                                );
                            }
                        }
                        *pooled
                    }
                    _ => {
                        let fresh = ScalarAssignmentState::new(assignment, solution);
                        visits = fresh.row_count();
                        fresh
                    }
                };
                if let Some(cost) = work.meter() {
                    cost.index_rows += visits as u128;
                }
                state.committed_generation = generation;
                state.guide_penalties = false;
                state.sequence_target = None;
                // Preview and static cursors never consult attribution. Leave alternate
                // committed steps entirely to the ordinary rotating traversal.
                if let Some(current) = generation.filter(|g| g.get() % 2 == 1) {
                    if let Some(w) = work
                        .ledger()
                        .filter(|w| w.protect_effects && w.learn_family)
                    {
                        w.meter.index_rows += w.penalties.refresh(
                            current,
                            assignment.target.descriptor_index,
                            penalties,
                        ) as u128;
                        state.guide_penalties = true;
                        if assignment.has_sequence_metadata() {
                            w.sequences.clear();
                            w.meter.index_rows +=
                                sequences(assignment.target.descriptor_index, &mut w.sequences)
                                    as u128;
                            state.target_sequence(&mut w.sequences);
                        }
                    }
                }
                let prefixes = generation.is_some()
                    && context.escape()
                    && !context.requires_move_signatures()
                    && !require_hard_improvement
                    && work
                        .ledger()
                        .is_some_and(|w| w.protect_effects && w.learn_family);
                self.assignment_cursor = Some(crate::phase::construction::grouped_scalar::ScalarAssignmentMoveCursor::with_pooled_state(options, state).with_interval_prefixes(prefixes));
            }
            crate::builder::ScalarGroupBindingKind::Candidates { candidate_provider } => {
                if work.stopped() {
                    return;
                }
                let mut candidates =
                    candidate_provider(solution, self.selector.limits(max_moves_per_step));
                let mut interrupted = || should_stop() || work.stopped();
                if interrupted() {
                    return;
                }
                context.apply_selection_order(
                    &mut candidates,
                    0xC0A1_E5CE_AAA0_0001 ^ group.group_name.len() as u64,
                );
                let mut seen_candidates = Vec::new();
                let mut targets = std::collections::HashSet::new();
                for candidate in candidates {
                    if interrupted() {
                        self.next_index = self.store.len();
                        return;
                    }
                    if self.store.len() >= max_moves_per_step {
                        break;
                    }
                    if candidate.edits().is_empty()
                        || seen_candidates
                            .iter()
                            .any(|seen_candidate| seen_candidate == &candidate)
                    {
                        continue;
                    }
                    targets.clear();
                    if candidate.edits().iter().any(|edit| {
                        !targets.insert((
                            edit.descriptor_index(),
                            edit.entity_index(),
                            edit.variable_name(),
                        ))
                    }) {
                        continue;
                    }

                    let Some(mov) = crate::phase::construction::grouped_scalar::compound_move_for_group_candidate(
                        group,
                        solution,
                        &candidate,
                    ) else {
                        continue;
                    };
                    let mov = mov.with_require_hard_improvement(require_hard_improvement);
                    if mov.is_doable_on(solution) {
                        self.store.push(mov);
                        seen_candidates.push(candidate);
                    }
                }
                if interrupted() {
                    self.next_index = self.store.len();
                }
            }
        }
    }
}

impl<S: PlanningSolution + 'static> GroupedScalarCursor<'_, S> {
    pub(crate) fn pull_group(
        &mut self,
        solution: &S,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
        penalties: impl FnOnce(usize, Option<&[usize]>, &mut Vec<usize>) -> usize,
        sequences: impl FnOnce(usize, &mut Vec<solverforge_scoring::SequenceMember>) -> usize,
    ) -> Option<CandidateId> {
        if should_stop() {
            return None;
        }
        if self.activation.is_some() {
            if let Some(w) = work.ledger() {
                if matches!(
                    self.selector.group.kind,
                    crate::builder::ScalarGroupBindingKind::Candidates { .. }
                ) && w.defer_effect()
                {
                    return None;
                }
            }
            if let Some(cost) = work.meter() {
                cost.opens += 1;
            }
        }
        self.activate(solution, should_stop, work, penalties, sequences);
        if self.next_index < self.store.len() {
            let id = CandidateId::new(self.next_index);
            self.next_index += 1;
            return Some(id);
        }
        let crate::builder::ScalarGroupBindingKind::Assignment(assignment) =
            &self.selector.group.kind
        else {
            return None;
        };
        let assignment_cursor = self.assignment_cursor.as_mut()?;
        let mov = assignment_cursor
            .pull_family(assignment, solution, should_stop, work)?
            .with_require_hard_improvement(self.selector.require_hard_improvement);
        let id = self.store.push(mov);
        self.next_index = id.index() + 1;
        Some(id)
    }

    /// Hands the assignment base back to the solve-owned slot when the step
    /// closes. Steps that never activated keep the returned pool as retained
    /// state; steps after activation move the maintained base back.
    pub(crate) fn into_pooled_assignment(mut self) -> Option<Box<ScalarAssignmentState>> {
        let returned = self
            .assignment_cursor
            .take()
            .map(crate::phase::construction::grouped_scalar::ScalarAssignmentMoveCursor::into_state)
            .map(Box::new);
        let pooled = returned.or_else(|| self.pooled_assignment.take());
        drop(self);
        pooled
    }
}

impl<S> MoveCursor<S, CompoundScalarMove<S>> for GroupedScalarCursor<'_, S>
where
    S: PlanningSolution + 'static,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        self.next_candidate_with_control(solution, &mut || false)
    }

    fn next_candidate_with_control<ShouldStop>(
        &mut self,
        solution: &S,
        should_stop: &mut ShouldStop,
    ) -> Option<CandidateId>
    where
        ShouldStop: FnMut() -> bool,
    {
        self.pull_group(solution, should_stop, &mut (), |_, _, _| 0, |_, _| 0)
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, CompoundScalarMove<S>>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> CompoundScalarMove<S> {
        self.store.take_candidate(id)
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}

impl<S> MoveSelector<S, CompoundScalarMove<S>> for GroupedScalarSelector<S>
where
    S: PlanningSolution + 'static,
{
    type Cursor<'a>
        = GroupedScalarCursor<'a, S>
    where
        Self: 'a;

    fn open_cursor<'a, D: solverforge_scoring::Director<S>>(
        &'a self,
        score_director: &D,
    ) -> Self::Cursor<'a> {
        self.open_cursor_with_context(score_director, MoveStreamContext::default())
    }

    fn open_cursor_with_context<'a, D: solverforge_scoring::Director<S>>(
        &'a self,
        score_director: &D,
        context: MoveStreamContext,
    ) -> Self::Cursor<'a> {
        let solution = score_director.working_solution();
        let max_moves_per_step = self.effective_max_moves_per_step(solution);
        GroupedScalarCursor {
            selector: self,
            store: CandidateStore::with_capacity(max_moves_per_step),
            next_index: 0,
            activation: (max_moves_per_step != 0).then_some(GroupedScalarActivation {
                max_moves_per_step,
                context,
            }),
            assignment_cursor: None,
            pooled_assignment: None,
        }
    }

    fn size<D: solverforge_scoring::Director<S>>(&self, score_director: &D) -> usize {
        self.effective_max_moves_per_step(score_director.working_solution())
    }
}

impl<S: PlanningSolution + 'static> GroupedScalarSelector<S> {
    /// Compiled-open entry that owns the retained solve-state slot.
    ///
    /// The pooled assignment base moves into the cursor for the step and is
    /// handed back when the step cursor is dropped.
    pub(crate) fn open_cursor_with_retained_state<'a, D: solverforge_scoring::Director<S>>(
        &'a self,
        state: &mut Option<Box<ScalarAssignmentState>>,
        score_director: &D,
        context: MoveStreamContext,
    ) -> GroupedScalarCursor<'a, S> {
        let mut cursor = self.open_cursor_with_context(score_director, context);
        cursor.pooled_assignment = state.take();
        cursor
    }
}
