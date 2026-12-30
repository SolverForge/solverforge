//! The one lazy cursor for callback and native compound-provider results.
//!
//! It deliberately owns provider scheduling rather than delegating to the
//! older typed group/repair selectors. A source policy is data in the compiled
//! graph; this cursor is the only code that interprets it.

use solverforge_config::SelectionOrder;
use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{
    ProviderNormalizationState, ProviderReasonArena, RawProviderCandidate,
    ResolvedProviderCandidate, RuntimeProviderLimits, RuntimeProviderRegistry,
};
#[cfg(test)]
use crate::builder::RuntimeScalarEdit;
#[path = "provider_cursor/samples.rs"]
mod samples;
use crate::heuristic::r#move::{RuntimeCompoundMove, RuntimeCompoundMoveKind};
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};
use samples::Samples;

use super::compiler::{
    CompiledProviderPlan, ProviderBindingPlan, ProviderBindingPolicy, ProviderMoveKind,
    ProviderSchedule,
};
use super::provider_telemetry::ConflictRepairCounts;

#[path = "provider_cursor/repair.rs"]
mod repair;

#[cfg(test)]
#[path = "provider_cursor/tests.rs"]
mod tests;

/// Cursor-owned, lazily initialized compound-provider stream.
///
/// Sources activate only on a scheduler-reached pull, including static
/// `OpenCursor` declarations. Unreached or limited-zero branches remain inert.
/// Samples borrow frozen slots for the phase. The preview solution and
/// reason arena are lent only for the duration of a pull.
pub(crate) struct RuntimeProviderCursor<'p, S>
where
    S: PlanningSolution + 'static,
{
    plan: &'p CompiledProviderPlan,
    context: MoveStreamContext,
    require_hard_improvement: bool,
    store: Samples<'p, S>,
    next_index: usize,
    prepared: bool,
}

impl<'p, S> RuntimeProviderCursor<'p, S>
where
    S: PlanningSolution + 'static,
{
    pub(crate) fn new(
        plan: &'p CompiledProviderPlan,
        context: MoveStreamContext,
        require_hard_improvement: bool,
    ) -> Self {
        Self {
            plan,

            context,
            require_hard_improvement,
            store: Samples::new(),
            next_index: 0,
            prepared: false,
        }
    }

    fn prepare(
        &mut self,
        solution: &S,
        registry: &'p RuntimeProviderRegistry<S>,
        reason_arena: &mut ProviderReasonArena,
        telemetry: &mut ConflictRepairCounts,
        work: &mut impl crate::stats::choice::Observe,
    ) {
        if self.prepared {
            return;
        }
        self.prepared = true;
        if let Some(cost) = work.meter() {
            cost.opens += 1;
        }
        match &self.plan.schedule {
            ProviderSchedule::Group {
                value_candidate_limit,
                requested_max_moves_per_step,
            } => self.prepare_group(
                solution,
                registry,
                *value_candidate_limit,
                *requested_max_moves_per_step,
                reason_arena,
                work,
            ),
            ProviderSchedule::Repair {
                constraints,
                max_matches_per_step,
                max_repairs_per_match,
                max_moves_per_step,
                include_soft_matches,
            } => self.prepare_repair(
                solution,
                registry,
                constraints,
                *max_matches_per_step,
                *max_repairs_per_match,
                *max_moves_per_step,
                *include_soft_matches,
                reason_arena,
                telemetry,
                work,
            ),
        }
    }

    fn prepare_group(
        &mut self,
        solution: &S,
        registry: &'p RuntimeProviderRegistry<S>,
        value_candidate_limit: Option<usize>,
        requested_max_moves_per_step: Option<usize>,
        reason_arena: &mut ProviderReasonArena,
        work: &mut impl crate::stats::choice::Observe,
    ) {
        for binding_index in 0..self.plan.bindings.len() {
            if work.stopped() {
                return;
            }
            let binding = &self.plan.bindings[binding_index];
            let max_moves = match binding.policy {
                ProviderBindingPolicy::CallbackGroup { .. } => {
                    // Python's public group callback contract treats an
                    // explicit zero as one candidate rather than a no-op.
                    requested_max_moves_per_step.unwrap_or(256).max(1)
                }
                ProviderBindingPolicy::StaticGroup {
                    declared_max_moves_per_step,
                    ..
                } => requested_max_moves_per_step
                    .or(declared_max_moves_per_step)
                    .unwrap_or(256),
                ProviderBindingPolicy::CallbackRepair { .. }
                | ProviderBindingPolicy::StaticRepair { .. } => continue,
            };
            if max_moves == 0 {
                continue;
            }
            let mut normalization = ProviderNormalizationState::default();
            let candidates = match binding.policy {
                ProviderBindingPolicy::CallbackGroup {
                    rotation_seed_salt, ..
                } => {
                    let limits = RuntimeProviderLimits::Group {
                        value_candidate_limit,
                        max_moves_per_step: Some(max_moves),
                    };
                    let raw = registry.pull_callback_raw(binding.handle, solution, limits);
                    if work.stopped() {
                        return;
                    }
                    if let Some(cost) = work.meter() {
                        cost.probes += raw.len() as u128;
                    }
                    let mut candidates = self.normalize(
                        solution,
                        registry,
                        binding,
                        raw,
                        &mut normalization,
                        reason_arena,
                    );
                    // Callback order is normalized/deduped first, capped in
                    // callback order, then step-rotated.
                    candidates.truncate(max_moves);
                    if self.context.selection_order() == SelectionOrder::Random
                        && candidates.len() > 1
                    {
                        self.push_random_group(
                            solution,
                            &mut candidates,
                            rotation_seed_salt,
                            max_moves,
                            work,
                        );
                        continue;
                    }
                    self.context.apply_selection_order_without_replacement(
                        &mut candidates,
                        rotation_seed_salt,
                    );
                    candidates
                }
                ProviderBindingPolicy::StaticGroup {
                    rotation_seed_salt, ..
                } => {
                    let crate::builder::RuntimeProviderHandle::StaticGroup(provider_index) =
                        binding.handle
                    else {
                        unreachable!("static group policy must retain a static group handle")
                    };
                    let native = registry.pull_static_group(
                        provider_index,
                        solution,
                        value_candidate_limit,
                        Some(max_moves),
                    );
                    if work.stopped() {
                        return;
                    }
                    // Native groups historically rotate provider output before
                    // validity/dedup filtering. Keep that source policy while
                    // resolving typed edits through the shared semantic kernel.
                    if let Some(cost) = work.meter() {
                        cost.probes += native.len() as u128;
                    }
                    normalize_draws(
                        self.context,
                        native,
                        rotation_seed_salt,
                        usize::MAX,
                        &mut normalization,
                        |batch, state| {
                            registry.normalize_static_group(
                                solution,
                                batch,
                                &binding.allowed_slots,
                                state,
                                reason_arena,
                            )
                        },
                    )
                }
                ProviderBindingPolicy::CallbackRepair { .. }
                | ProviderBindingPolicy::StaticRepair { .. } => unreachable!(),
            };
            for candidate in candidates {
                if work.stopped() || self.store.len() >= max_moves {
                    break;
                }
                self.push_candidate(solution, candidate);
            }
        }
    }

    fn normalize(
        &self,
        solution: &S,
        registry: &'p RuntimeProviderRegistry<S>,
        binding: &ProviderBindingPlan,
        raw: Vec<RawProviderCandidate>,
        state: &mut ProviderNormalizationState,
        reason_arena: &mut ProviderReasonArena,
    ) -> Vec<ResolvedProviderCandidate<'p, S>> {
        registry.normalize_or_raise(solution, raw, &binding.allowed_slots, state, reason_arena)
    }

    // Callback draws occur after normalization, so repeats survive as distinct
    // occurrences. Each sampled source supplies its edits exactly once.
    fn push_random_group(
        &mut self,
        solution: &S,
        candidates: &mut [ResolvedProviderCandidate<'p, S>],
        salt: u64,
        max_moves: usize,
        work: &mut impl crate::stats::choice::Observe,
    ) {
        let len = candidates.len();
        enum Source {
            Unseen,
            Filtered,
            Ready(CandidateId),
        }
        let mut sources: Vec<_> = (0..len).map(|_| Source::Unseen).collect();
        for offset in 0..len {
            if work.stopped() || self.store.len() >= max_moves {
                break;
            }
            let index = self.context.selection_index(offset, len, salt);
            // All draws in this opening see the same preview. A no-op stays
            // a no-op; it consumes its draw but not the move allowance.
            match sources[index] {
                Source::Filtered => continue,
                Source::Ready(id) => {
                    self.store.repeat(id);
                    continue;
                }
                Source::Unseen => {}
            }
            let candidate = &mut candidates[index];
            let id = CandidateId::new(self.store.len());
            sources[index] = if self.push_candidate(
                solution,
                ResolvedProviderCandidate {
                    reason: candidate.reason,
                    edits: std::mem::take(&mut candidate.edits),
                },
            ) {
                Source::Ready(id)
            } else {
                Source::Filtered
            };
        }
    }

    fn push_candidate(
        &mut self,
        solution: &S,
        candidate: ResolvedProviderCandidate<'p, S>,
    ) -> bool {
        let mov = RuntimeCompoundMove::new(
            runtime_move_kind(self.plan.move_kind),
            candidate.reason,
            candidate.edits,
            self.require_hard_improvement,
        );
        let doable = mov.is_doable_on(solution);
        if doable {
            self.store.push(mov);
        }
        doable
    }
}

impl<'p, S> RuntimeProviderCursor<'p, S>
where
    S: PlanningSolution + 'static,
{
    /// Pulls one candidate through the caller-owned per-execution reason
    /// arena. The arena is borrowed only while a provider is prepared; the
    /// cursor never retains it between pulls. Conflict-repair outcomes are
    /// counted into the caller-owned `telemetry`; group providers count none.
    pub(crate) fn next_candidate(
        &mut self,
        solution: &S,
        registry: &'p RuntimeProviderRegistry<S>,
        reason_arena: &mut ProviderReasonArena,
        telemetry: &mut ConflictRepairCounts,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        self.prepare(solution, registry, reason_arena, telemetry, work);
        if work.stopped() {
            self.next_index = self.store.len();
            return None;
        }
        while self.next_index < self.store.len() {
            let id = CandidateId::new(self.next_index);
            self.next_index += 1;
            if self.store.source(id).is_some() {
                if matches!(self.plan.schedule, ProviderSchedule::Repair { .. }) {
                    telemetry.exposed += 1;
                }
                return Some(id);
            }
        }
        None
    }

    pub(crate) fn transfer(
        &mut self,
        id: CandidateId,
    ) -> (CandidateId, Option<RuntimeCompoundMove<'p, S>>) {
        let source = self.store.source(id).expect("live provider occurrence");
        (source, self.store.moves[source.index()].take())
    }

    pub(crate) fn source(&self, id: CandidateId) -> Option<CandidateId> {
        self.store.source(id)
    }

    pub(crate) fn select_source(&mut self, source: CandidateId) {
        self.store.select(source);
    }

    pub(crate) fn release_draw(&mut self, id: CandidateId) -> Option<(CandidateId, bool)> {
        self.store.release(id)
    }

    #[cfg(test)]
    pub(crate) fn take_candidate(&mut self, id: CandidateId) -> RuntimeCompoundMove<'p, S> {
        let (source, mov) = self.transfer(id);
        self.release(id);
        self.select_source(source);
        mov.expect("winner taken once")
    }

    #[cfg(test)]
    pub(crate) fn storage(&self, id: CandidateId) -> Option<*const RuntimeScalarEdit<'p, S>> {
        self.store.moves[self.source(id)?.index()]
            .as_ref()
            .map(RuntimeCompoundMove::storage)
    }

    #[cfg(test)]
    pub(crate) fn release(&mut self, id: CandidateId) -> bool {
        self.release_draw(id).is_some()
    }
}

fn runtime_move_kind(kind: ProviderMoveKind) -> RuntimeCompoundMoveKind {
    match kind {
        ProviderMoveKind::Grouped => RuntimeCompoundMoveKind::Grouped,
        ProviderMoveKind::ConflictRepair => RuntimeCompoundMoveKind::ConflictRepair,
        ProviderMoveKind::CompoundConflictRepair => RuntimeCompoundMoveKind::CompoundConflictRepair,
    }
}

// Native draws precede normalization. A second draw of a valid source is
// necessarily a duplicate; an illegal source stays illegal on every draw.
// Move each selected payload into the owned registry API exactly once.
fn normalize_draws<T, U>(
    context: MoveStreamContext,
    mut native: Vec<T>,
    salt: u64,
    limit: usize,
    state: &mut ProviderNormalizationState,
    mut normalize: impl FnMut(Vec<T>, &mut ProviderNormalizationState) -> Vec<U>,
) -> Vec<U> {
    let len = native.len();
    if context.selection_order() != SelectionOrder::Random || len < 2 {
        context.apply_selection_order_without_replacement(&mut native, salt);
        native.truncate(limit);
        return normalize(native, state);
    }
    let mut sources = native.into_iter().map(Some).collect::<Vec<_>>();
    let mut illegal = vec![false; len];
    let mut normalized = Vec::new();
    for offset in 0..len.min(limit) {
        let index = context.selection_index(offset, len, salt);
        if let Some(source) = sources[index].take() {
            let before = state.illegal_filtered;
            normalized.extend(normalize(vec![source], state));
            illegal[index] = state.illegal_filtered != before;
        } else if illegal[index] {
            state.illegal_filtered += 1;
        } else {
            state.duplicate_filtered += 1;
        }
    }
    normalized
}
