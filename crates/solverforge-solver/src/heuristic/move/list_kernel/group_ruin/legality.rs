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
    owners: &[usize],
    score_director: &D,
    control: &mut impl super::super::Control,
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
    for (i, &(entity, position)) in removed.iter().enumerate() {
        if !control.poll()
            || position >= access.list_len(solution, entity)
            || (plan.eliminate && entity != removed[0].0)
        {
            return false;
        }
        for chunk in removed[i + 1..].chunks(64) {
            if !control.poll() || chunk.contains(&(entity, position)) {
                return false;
            }
        }
    }
    for &entity in owners {
        if !control.poll()
            || crate::pinning::entity_is_pinned(score_director, descriptor_index, entity)
        {
            return false;
        }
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
    if plan.eliminate && removed.len() != access.list_len(solution, removed[0].0) {
        return false;
    }
    let entity_count = access.entity_count(solution);
    if plan.chain
        && (!(2..=4).contains(&plan.unit_ends.len()) || owners.len() != plan.unit_ends.len())
    {
        return false;
    }
    'units: for unit in plan.units() {
        let next = unit.end;
        let Some(restriction) =
            unit_restriction(access, solution, entity_count, &removed[unit], control)
        else {
            return false;
        };
        if plan.chain {
            if let Some(&(owner, _)) = removed.get(next) {
                if !restriction.allows(owner) {
                    return false;
                }
                continue;
            }
        } else if plan.eliminate && restriction != OwnerRestriction::Unrestricted {
            return false;
        }
        for destination in restriction.candidates(entity_count) {
            if !control.poll() {
                return false;
            }
            let permitted = if plan.chain {
                !owners.contains(&destination) || (owners.len() >= 3 && destination == removed[0].0)
            } else {
                plan.permits(access, solution, destination)
            };
            if permitted
                && !crate::pinning::entity_is_pinned(score_director, descriptor_index, destination)
            {
                continue 'units;
            }
        }
        return false;
    }
    control.poll()
}

pub(super) fn unit_restriction<S, A>(
    access: &A,
    solution: &S,
    entity_count: usize,
    members: &[(usize, usize)],
    control: &mut impl super::super::Control,
) -> Option<OwnerRestriction>
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
{
    if !control.poll() {
        return None;
    }
    let mut restriction = OwnerRestriction::Unrestricted;
    if access.has_owner_binding() {
        for &(entity, position) in members {
            if !control.poll() {
                return None;
            }
            let element = access
                .list_get(solution, entity, position)
                .expect("a ruined member position holds the member");
            restriction =
                restriction.and(access.owner_restriction(solution, entity_count, &element));
        }
    }
    Some(restriction)
}
