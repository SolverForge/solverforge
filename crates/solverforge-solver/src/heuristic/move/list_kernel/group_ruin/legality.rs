//! Shared owner legality before removal and during joint placement.
use super::{Director, GroupRuinPlan, ListRuinAccess, OwnerRestriction, PlanningSolution};

impl GroupRuinPlan {
    pub(super) fn permits<S: PlanningSolution, A: ListRuinAccess<S>>(
        &self,
        access: &A,
        solution: &S,
        owner: usize,
    ) -> bool {
        !self.eliminate || (owner != self.removed[0].0 && access.list_len(solution, owner) > 0)
    }
}

pub(crate) fn group_ruin_is_doable<S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    score_director: &D,
) -> bool
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    if plan.removed.is_empty() {
        return false;
    }
    let solution = score_director.working_solution();
    let descriptor_index = access.descriptor_index();
    let removed = &plan.removed;
    let owners = plan.entities();
    if super::super::group::has_duplicate(removed)
        || removed
            .iter()
            .any(|&(entity, position)| position >= access.list_len(solution, entity))
        || owners.iter().any(|&entity| {
            crate::pinning::entity_is_pinned(score_director, descriptor_index, entity)
        })
    {
        return false;
    }
    if plan.regional {
        return !plan.eliminate
            && !plan.chain
            && !access.has_owner_binding()
            && removed.len() <= 8
            && (3..=5).contains(&owners.len())
            && plan.unit_ends.len() == removed.len()
            && plan
                .unit_ends
                .iter()
                .enumerate()
                .all(|(i, &end)| usize::from(end) == i + 1);
    }
    if plan.eliminate
        && (removed.len() != access.list_len(solution, removed[0].0)
            || removed.iter().any(|&(owner, _)| owner != removed[0].0))
    {
        return false;
    }
    let entity_count = access.entity_count(solution);
    if plan.chain {
        if !(2..=4).contains(&plan.unit_ends.len()) || owners.len() != plan.unit_ends.len() {
            return false;
        }
        return plan.units().all(|unit| {
            let next = unit.end;
            let restriction = unit_restriction(access, solution, entity_count, &removed[unit]);
            if let Some(&(owner, _)) = removed.get(next) {
                restriction.allows(owner)
            } else {
                (0..entity_count).any(|e| {
                    (!owners.contains(&e) || (owners.len() >= 3 && e == removed[0].0))
                        && restriction.allows(e)
                        && !crate::pinning::entity_is_pinned(score_director, descriptor_index, e)
                })
            }
        });
    }
    plan.units().all(|unit| {
        let restriction = unit_restriction(access, solution, entity_count, &plan.removed[unit]);
        if plan.eliminate && restriction != OwnerRestriction::Unrestricted {
            return false;
        }
        (0..entity_count).any(|destination| {
            restriction.allows(destination)
                && plan.permits(access, solution, destination)
                && !crate::pinning::entity_is_pinned(score_director, descriptor_index, destination)
        })
    })
}

pub(super) fn unit_restriction<S, A>(
    access: &A,
    solution: &S,
    entity_count: usize,
    members: &[(usize, usize)],
) -> OwnerRestriction
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
{
    if !access.has_owner_binding() {
        return OwnerRestriction::Unrestricted;
    }
    members.iter().fold(
        OwnerRestriction::Unrestricted,
        |restriction, &(entity, position)| {
            let element = access
                .list_get(solution, entity, position)
                .expect("a ruined member position holds the member");
            restriction.and(access.owner_restriction(solution, entity_count, &element))
        },
    )
}
