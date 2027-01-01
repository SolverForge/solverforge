//! Conflict-repair scheduling for the provider cursor.
//!
//! Every conflict-repair outcome is counted here, where the cursor decides
//! it: raw provider results, normalization drops and not-doable drops.

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::{
    provider::resolver::NormalizedCandidates, ProviderReasonArena, ProviderStorage,
    RuntimeProviderLimits,
};
use crate::runtime::compiler::ProviderBindingPolicy;
use crate::runtime::provider_telemetry::ConflictRepairCounts;
use crate::RepairLimits;

use super::RuntimeProviderCursor;

impl<'p, S> RuntimeProviderCursor<'p, S>
where
    S: PlanningSolution + 'static,
{
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_repair<V, DM, IDM>(
        &mut self,
        solution: &S,
        providers: &'p ProviderStorage<S, V, DM, IDM>,
        constraints: &[String],
        max_matches_per_step: usize,
        max_repairs_per_match: usize,
        max_moves_per_step: usize,
        include_soft_matches: bool,
        reason_arena: &mut ProviderReasonArena,
        telemetry: &mut ConflictRepairCounts,
        work: &mut impl crate::stats::choice::Observe,
    ) {
        if constraints.is_empty()
            || max_matches_per_step == 0
            || max_repairs_per_match == 0
            || max_moves_per_step == 0
        {
            return;
        }
        let mut provider_invocations = 0usize;
        self.prepare_callback_repairs(
            solution,
            providers,
            constraints,
            RepairLimits {
                max_matches_per_step,
                max_repairs_per_match,
                max_moves_per_step,
            },
            include_soft_matches,
            &mut provider_invocations,
            reason_arena,
            telemetry,
            work,
        );
        if !work.stopped()
            && self.store.len() < max_moves_per_step
            && provider_invocations < max_matches_per_step
        {
            self.prepare_static_repairs(
                solution,
                providers,
                constraints,
                RepairLimits {
                    max_matches_per_step,
                    max_repairs_per_match,
                    max_moves_per_step,
                },
                &mut provider_invocations,
                reason_arena,
                telemetry,
                work,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_callback_repairs<V, DM, IDM>(
        &mut self,
        solution: &S,
        providers: &'p ProviderStorage<S, V, DM, IDM>,
        constraints: &[String],
        limits: RepairLimits,
        include_soft_matches: bool,
        provider_invocations: &mut usize,
        reason_arena: &mut ProviderReasonArena,
        telemetry: &mut ConflictRepairCounts,
        work: &mut impl crate::stats::choice::Observe,
    ) {
        let RepairLimits {
            max_matches_per_step,
            max_repairs_per_match,
            max_moves_per_step,
        } = limits;
        let mut indexes = self
            .plan
            .bindings
            .iter()
            .enumerate()
            .filter_map(|(index, binding)| {
                matches!(binding.policy, ProviderBindingPolicy::CallbackRepair { .. })
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        let Some(&first_index) = indexes.first() else {
            return;
        };
        let ProviderBindingPolicy::CallbackRepair {
            rotation_seed_salt, ..
        } = self.plan.bindings[first_index].policy
        else {
            unreachable!();
        };
        // Rotate the complete callback declaration stream before testing
        // constraint membership. A multi-constraint provider is called once.
        self.context
            .apply_selection_order(&mut indexes, rotation_seed_salt);
        for binding_index in indexes {
            if work.stopped()
                || self.store.len() >= max_moves_per_step
                || *provider_invocations >= max_matches_per_step
            {
                break;
            }
            let binding = &self.plan.bindings[binding_index];
            if !providers
                .registry
                .declares_any_constraint(binding.handle, constraints)
            {
                continue;
            }
            *provider_invocations += 1;
            let raw = providers.registry.pull_callback_raw(
                binding.handle,
                solution,
                RuntimeProviderLimits::Repair {
                    constraints,
                    max_matches_per_step,
                    max_repairs_per_match,
                    max_moves_per_step,
                    include_soft_matches,
                },
            );
            telemetry.provider_generated += raw.len() as u64;
            if work.stopped() {
                return;
            }
            let mut normalization = NormalizedCandidates::default();
            if let Some(cost) = work.meter() {
                cost.probes += raw.len() as u128;
            }
            providers.normalize_or_raise(
                solution,
                raw,
                &self.plan.callback_slots,
                &mut normalization,
                reason_arena,
            );
            telemetry.record_normalization(&normalization.counts);
            let mut candidates = normalization.into_candidates();
            candidates.truncate(max_repairs_per_match);
            for candidate in candidates {
                if work.stopped() || self.store.len() >= max_moves_per_step {
                    break;
                }
                if !self.push_candidate(solution, candidate) {
                    telemetry.not_doable_filtered += 1;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_static_repairs<V, DM, IDM>(
        &mut self,
        solution: &S,
        providers: &'p ProviderStorage<S, V, DM, IDM>,
        constraints: &[String],
        limits: RepairLimits,
        provider_invocations: &mut usize,
        reason_arena: &mut ProviderReasonArena,
        telemetry: &mut ConflictRepairCounts,
        work: &mut impl crate::stats::choice::Observe,
    ) {
        let RepairLimits {
            max_matches_per_step,
            max_repairs_per_match,
            max_moves_per_step,
        } = limits;
        let static_indexes = self
            .plan
            .bindings
            .iter()
            .enumerate()
            .filter_map(|(index, binding)| {
                matches!(binding.policy, ProviderBindingPolicy::StaticRepair { .. })
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        let Some(&first_index) = static_indexes.first() else {
            return;
        };
        let ProviderBindingPolicy::StaticRepair {
            constraint_rotation_seed_salt,
            provider_rotation_seed_salt,
            spec_rotation_seed_salt,
            ..
        } = self.plan.bindings[first_index].policy
        else {
            unreachable!();
        };
        let mut constraint_indexes = (0..constraints.len()).collect::<Vec<_>>();
        self.context.apply_selection_order(
            &mut constraint_indexes,
            constraint_rotation_seed_salt ^ max_moves_per_step as u64,
        );
        // Static bindings share one deduplication scope. Keep even no-ops
        // available for exact comparison until the last provider returns.
        let mut normalization = NormalizedCandidates::default();
        let mut remaining = max_moves_per_step - self.store.len();
        let mut accepted = Vec::new();
        'constraints: for constraint_index in constraint_indexes {
            if work.stopped() {
                break 'constraints;
            }
            let constraint = &constraints[constraint_index];
            let mut indexes = static_indexes
                .iter()
                .copied()
                .filter(|&binding_index| {
                    providers
                        .registry
                        .declares_constraint(self.plan.bindings[binding_index].handle, constraint)
                })
                .collect::<Vec<_>>();
            self.context.apply_selection_order(
                &mut indexes,
                provider_rotation_seed_salt ^ constraint_index as u64,
            );
            for binding_index in indexes {
                if work.stopped() || remaining == 0 || *provider_invocations >= max_matches_per_step
                {
                    break 'constraints;
                }
                *provider_invocations += 1;
                let binding = &self.plan.bindings[binding_index];
                let crate::builder::RuntimeProviderHandle::StaticRepair(provider_index) =
                    binding.handle
                else {
                    unreachable!("static repair policy must retain a static repair handle")
                };
                let native =
                    providers
                        .registry
                        .pull_static_repair(provider_index, solution, limits);
                telemetry.provider_generated += native.len() as u64;
                if work.stopped() {
                    break 'constraints;
                }
                if let Some(cost) = work.meter() {
                    cost.probes += native.len().min(max_repairs_per_match) as u128;
                }
                let start = normalization.candidates().len();
                super::normalize_draws(
                    self.context,
                    native,
                    spec_rotation_seed_salt ^ binding.declared_schema_index as u64,
                    max_repairs_per_match,
                    &mut normalization,
                    |batch, state| {
                        providers.normalize_static_repair(
                            solution,
                            batch,
                            &self.plan.static_slots,
                            state,
                            reason_arena,
                        )
                    },
                );
                for candidate in &normalization.candidates()[start..] {
                    if work.stopped() || remaining == 0 {
                        break 'constraints;
                    }
                    // Normalization already verified distinct, legal targets
                    // against this same immutable preview.
                    let changes = candidate.edits.iter().any(|edit| {
                        edit.slot.current_value(solution, edit.entity_index) != edit.to_value
                    });
                    accepted.push(changes);
                    if changes {
                        remaining -= 1;
                    } else {
                        telemetry.not_doable_filtered += 1;
                    }
                }
            }
        }
        telemetry.record_normalization(&normalization.counts);
        for (candidate, keep) in normalization.into_candidates().into_iter().zip(accepted) {
            if keep {
                self.store.push(self.compound_move(candidate));
            }
        }
    }
}
