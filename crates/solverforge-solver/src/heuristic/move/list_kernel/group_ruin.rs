//! Ruin and recreate of whole element groups.
//!
//! A ruin removes every member of each selected group, wherever it sits.
//! Recreate then inserts the units in the plan's order, each at its best
//! bounded joint placement on the owners all its members allow, given the
//! units placed before it. Units are whole groups or single ungrouped
//! elements; members of a unit always land on one owner, in declared order.

use smallvec::{smallvec, SmallVec};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::metadata::{encode_usize, hash_str, MoveTabuScope};
use crate::heuristic::r#move::MoveTabuSignature;
use crate::list_groups::{JointBounds, JointSearch};
use crate::list_placement::OwnerRestriction;
use crate::stats::CandidateTraceIdentity;

use super::ruin::{placements_restore_sources, restore_values, retract_placements};
use super::{ListMoveAccess, ListRuinAccess, RuinUndo};

/// The elements one group ruin removes, grouped into recreate units.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GroupRuinPlan {
    /// `(entity, position)` of every removed element: units one after
    /// another, each unit's members in declared order.
    pub(crate) removed: SmallVec<[(usize, usize); 8]>,
    /// End offset in `removed` of each unit.
    pub(crate) unit_ends: SmallVec<[u16; 8]>,
    pub(crate) bounds: JointBounds,
    pub(crate) regional: bool,
    pub(crate) eliminate: bool,
    pub(crate) widen: bool,
    pub(crate) chain: bool,
    pub(crate) skip_empty_destinations: bool,
}

impl GroupRuinPlan {
    fn units(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        let mut start = 0;
        self.unit_ends.iter().map(move |&end| {
            let range = start..usize::from(end);
            start = usize::from(end);
            range
        })
    }
}

mod chain;
mod descent;
mod legality;
mod regret;
pub(crate) use legality::group_ruin_is_doable;
use legality::unit_restriction;

pub(crate) fn group_ruin_do_move<S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    owners: &[usize],
    score_director: &mut D,
) -> RuinUndo
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    group_ruin_trial(access, plan, owners, score_director, &mut ())
}

pub(crate) fn group_ruin_trial<S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    owners: &[usize],
    score_director: &mut D,
    control: &mut impl super::Control,
) -> RuinUndo
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    if plan.regional || plan.eliminate || plan.chain {
        return reconstruct::<true, _, _, _>(
            access,
            plan,
            owners,
            score_director,
            &mut regret::Allowance::new(control),
        );
    }
    reconstruct::<false, _, _, _>(access, plan, owners, score_director, control)
}

// Regional, elimination and chain repairs use a local allowance. Specialize at
// that boundary so ordinary repairs do not carry the regret and descent code.
fn reconstruct<const BOUNDED: bool, S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    owners: &[usize],
    score_director: &mut D,
    control: &mut impl super::Control,
) -> RuinUndo
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    let entity_count = access.entity_count(score_director.working_solution());
    // A chain indexes restrictions by link. Other unbound plans do not
    // need a row for every unit just to store Unrestricted.
    let mut restrictions = SmallVec::<[OwnerRestriction; 8]>::new();
    if plan.chain || access.has_owner_binding() {
        for unit in plan.units() {
            let Some(restriction) = unit_restriction(
                access,
                score_director.working_solution(),
                entity_count,
                &plan.removed[unit],
                control,
            ) else {
                return RuinUndo::new();
            };
            restrictions.push(restriction);
        }
    }

    if BOUNDED
        && (plan.regional || plan.eliminate)
        && restrictions
            .iter()
            .any(|r| *r != OwnerRestriction::Unrestricted)
    {
        return RuinUndo::new();
    }
    if !control.edit() {
        return RuinUndo::new();
    }
    let Some(mut values) =
        super::replay::remove_members(access, &plan.removed, score_director, control)
    else {
        return RuinUndo::new();
    };

    if BOUNDED && plan.chain {
        return chain::transfer(
            access,
            plan,
            score_director,
            control,
            &mut values,
            &restrictions,
        );
    }
    let mut placements = RuinUndo::new();
    let mut eligible = SmallVec::<[usize; 16]>::new();
    let destinations = if BOUNDED && plan.regional {
        // Every source was occupied and movable before removal. Include it
        // even if its last stop is in the repair, but never open a new route.
        owners
    } else if BOUNDED {
        for e in 0..entity_count {
            if !control.poll() {
                restore_unplaced(access, plan, &placements, &mut values, score_director);
                return RuinUndo::new();
            }
            if plan.permits(access, score_director.working_solution(), e)
                && !crate::pinning::entity_is_pinned(score_director, descriptor_index, e)
            {
                eligible.push(e);
            }
        }
        eligible.as_slice()
    } else {
        &[]
    };
    let mut gaps = joint::PlacedGaps::default();
    let mut targets = SmallVec::<[usize; 16]>::new();
    let mut lengths = SmallVec::<[usize; 16]>::new();
    for (unit_index, unit) in plan.units().enumerate() {
        let (unit, choice) = if BOUNDED {
            let Some(chosen) = regret::choose(
                access,
                plan,
                score_director,
                control,
                &mut values,
                &gaps,
                destinations,
            ) else {
                restore_unplaced(access, plan, &placements, &mut values, score_director);
                return RuinUndo::new();
            };
            chosen
        } else {
            let restriction = restrictions
                .get(unit_index)
                .copied()
                .unwrap_or(OwnerRestriction::Unrestricted);
            targets.clear();
            lengths.clear();
            let mut starts = 0u64;
            let mut longest = 0;
            let skip_empty = plan.skip_empty_destinations && !access.has_owner_binding();
            for destination in (0..entity_count).take_while(|_| control.poll()) {
                let len = access.list_len(score_director.working_solution(), destination);
                lengths.push(len);
                if restriction.allows(destination)
                    && !crate::pinning::entity_is_pinned(
                        score_director,
                        descriptor_index,
                        destination,
                    )
                    && !(skip_empty && len == 0)
                {
                    starts = starts.saturating_add((len as u64).saturating_add(1));
                    longest = longest.max(len);
                    targets.push(destination);
                }
            }
            if lengths.len() != entity_count || !control.poll() {
                restore_unplaced(access, plan, &placements, &mut values, score_director);
                return RuinUndo::new();
            }
            // The first member chooses a start; each later member skips at
            // most the configured gap or the whole original list. Ranking
            // and expansion visit disjoint placements. Gap exclusions cost
            // an attempt even though they never request a score.
            let gap = plan.bounds.max_member_gap().unwrap_or(longest).min(longest);
            let choices = (gap as u64).saturating_add(1);
            let attempts = starts.saturating_mul(choices.saturating_pow((unit.len() - 1) as u32));
            let search = control.with_edits(attempts, |control| {
                probe(
                    access,
                    plan,
                    score_director,
                    control,
                    &mut values[unit.start..unit.end],
                    &gaps,
                    &targets,
                    None,
                    |entity| lengths[entity],
                )
            });
            let JointSearch::Done {
                best: Some(choice), ..
            } = search
            else {
                restore_unplaced(access, plan, &placements, &mut values, score_director);
                return RuinUndo::new();
            };
            (unit, choice)
        };
        if !control.edit()
            || (plan.bounds.max_member_gap().is_some()
                && unit_index + 1 < plan.unit_ends.len()
                && !gaps.insert(choice.entity, &choice.positions, control))
        {
            restore_unplaced(access, plan, &placements, &mut values, score_director);
            return RuinUndo::new();
        }
        score_director.before_variable_changed(descriptor_index, choice.entity);
        for (removed_index, &position) in unit.zip(choice.positions.iter()) {
            if !control.poll() {
                score_director.after_variable_changed(descriptor_index, choice.entity);
                restore_unplaced(access, plan, &placements, &mut values, score_director);
                return RuinUndo::new();
            }
            access.list_insert(
                score_director.working_solution_mut(),
                choice.entity,
                position,
                values[removed_index]
                    .take()
                    .expect("the placed unit's members are held"),
            );
            placements.push((choice.entity, position, removed_index));
        }
        score_director.after_variable_changed(descriptor_index, choice.entity);
    }
    if BOUNDED {
        descent::improve(
            access,
            destinations,
            plan,
            score_director,
            control,
            &mut values,
            &mut placements,
        );
    }
    if !control.poll() {
        restore_unplaced(access, plan, &placements, &mut values, score_director);
        return RuinUndo::new();
    }
    placements
}

mod joint;
use joint::probe;

/// Takes back the placements already made, then restores every removed
/// element to its original position.
fn restore_unplaced<S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    placements: &RuinUndo,
    values: &mut [Option<A::Element>],
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    // Each reverse removal sees its insertion coordinate again. Collect
    // both placed and pending values directly into one source-ordered undo.
    let mut restored = SmallVec::with_capacity(plan.removed.len());
    let mut recover = |index: usize, value| {
        let (owner, position) = plan.removed[index];
        restored.push((owner, position, value));
    };
    retract_placements(access, placements, score_director, &mut recover);
    for (index, pending) in values.iter_mut().enumerate() {
        if let Some(value) = pending.take() {
            recover(index, value);
        }
    }
    assert_eq!(restored.len(), plan.removed.len());
    restore_values(access, restored, score_director);
}

/// Whether a group ruin that returned `placements` put every removed member
/// back at its source entity and original position. An empty record means
/// recreate found no placement and restored every member itself.
pub(crate) fn group_ruin_left_solution_unchanged(
    plan: &GroupRuinPlan,
    placements: &RuinUndo,
) -> bool {
    placements_restore_sources(placements, |removed_index| {
        plan.removed.get(removed_index).copied()
    })
}

pub(crate) fn group_ruin_undo_move<S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    placements: &RuinUndo,
    score_director: &mut D,
) where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    // Failed trials already restored their pending members.
    if placements.is_empty() {
        return;
    }
    restore_unplaced(access, plan, placements, &mut [], score_director);
}

pub(crate) fn group_ruin_tabu_signature<S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    owners: &[usize],
    score_director: &D,
) -> MoveTabuSignature
where
    S: PlanningSolution,
    A: ListMoveAccess<S>,
    D: Director<S>,
{
    let solution = score_director.working_solution();
    let scope = MoveTabuScope::new(access.descriptor_index(), access.variable_name());
    let mut move_id: SmallVec<[u64; 8]> = smallvec![
        encode_usize(access.descriptor_index()),
        hash_str(access.variable_name()),
        encode_usize(plan.removed.len())
    ];
    for &(entity, position) in &plan.removed {
        move_id.push(encode_usize(entity));
        move_id.push(encode_usize(position));
    }
    if plan.regional {
        move_id.push(hash_str("list_regional_repair"));
    }
    if plan.chain {
        move_id.push(hash_str("list_chain"));
    }
    if plan.eliminate {
        move_id.push(hash_str("list_eliminate"));
    }
    let values_start = move_id.len();
    move_id.extend(plan.removed.iter().map(|&(entity, position)| {
        access.tabu_value_id(
            solution,
            access.list_get(solution, entity, position).as_ref(),
        )
    }));
    let mut signature = MoveTabuSignature::from_self_undoing_identity(scope, move_id)
        .with_entity_tokens(
            owners
                .iter()
                .map(|&owner| scope.entity_token(encode_usize(owner))),
        );
    signature.destination_value_tokens.extend(
        signature.move_id[values_start..]
            .iter()
            .map(|&id| scope.value_token(id)),
    );
    signature
}

pub(crate) fn group_ruin_candidate_trace_identity<S, A>(
    access: &A,
    plan: &GroupRuinPlan,
) -> CandidateTraceIdentity
where
    A: ListMoveAccess<S>,
{
    use crate::CandidateTraceCoordinate as Coordinate;
    // Singleton boundaries are implicit; otherwise identify each joint unit.
    let boundaries = (plan.unit_ends.len() != plan.removed.len()).then(|| {
        std::iter::once(Coordinate::from("unit_ends")).chain(
            plan.unit_ends
                .iter()
                .map(|&end| Coordinate::from(usize::from(end))),
        )
    });
    CandidateTraceIdentity::logical_move(
        access.descriptor_index(),
        access.variable_name(),
        if plan.regional {
            "list_regional_repair"
        } else if plan.chain {
            "list_chain"
        } else if plan.eliminate {
            "list_eliminate"
        } else {
            "list_group_ruin"
        },
        plan.removed
            .iter()
            .flat_map(|&(entity, position)| [entity, position])
            .map(Coordinate::from)
            .chain(boundaries.into_iter().flatten()),
    )
}
