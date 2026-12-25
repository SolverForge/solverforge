//! Two-link displacement. A path owns its pending values until the last
//! link closes. Distinct owners prevent loops without pruning siblings.
use super::super::Control;
use super::{
    restore_unplaced, Director, GroupRuinPlan, ListRuinAccess, OwnerRestriction, PlanningSolution,
    RuinUndo, SmallVec,
};
use crate::list_groups::JointPlacements;

const MAX_CLOSURES: usize = 64;

struct Trail<'a, E> {
    values: &'a mut SmallVec<[Option<E>; 8]>,
    placed: RuinUndo,
}

impl<E> Trail<'_, E> {
    fn push<S: PlanningSolution, A: ListRuinAccess<S, Element = E>, D: Director<S>>(
        &mut self,
        access: &A,
        d: &mut D,
        owner: usize,
        positions: &[usize],
    ) {
        let descriptor = access.descriptor_index();
        d.before_variable_changed(descriptor, owner);
        for &pos in positions {
            let index = self.placed.len();
            access.list_insert(
                d.working_solution_mut(),
                owner,
                pos,
                self.values[index].take().expect("pending member"),
            );
            self.placed.push((owner, pos, index));
        }
        d.after_variable_changed(descriptor, owner);
    }
    fn rewind<S: PlanningSolution, A: ListRuinAccess<S, Element = E>, D: Director<S>>(
        &mut self,
        access: &A,
        d: &mut D,
        mark: usize,
    ) {
        let descriptor = access.descriptor_index();
        while self.placed.len() > mark {
            let owner = self.placed.last().unwrap().0;
            d.before_variable_changed(descriptor, owner);
            while self.placed.len() > mark && self.placed.last().is_some_and(|p| p.0 == owner) {
                let (_, pos, index) = self.placed.pop().unwrap();
                self.values[index] = Some(access.list_remove(d.working_solution_mut(), owner, pos));
            }
            d.after_variable_changed(descriptor, owner);
        }
    }
}

pub(super) fn transfer<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    plan: &GroupRuinPlan,
    d: &mut D,
    control: &mut impl Control,
    values: &mut SmallVec<[Option<A::Element>; 8]>,
    restrictions: &[OwnerRestriction],
) -> RuinUndo {
    let split = usize::from(plan.unit_ends[0]);
    let source = plan.removed[0].0;
    let middle = plan.removed[split].0;
    let owners = access.entity_count(d.working_solution());
    let mut trail = Trail {
        values,
        placed: RuinUndo::new(),
    };
    let gap = plan.bounds.max_member_gap();
    let mut prefix =
        JointPlacements::new(split, access.list_len(d.working_solution(), middle), gap);
    let mut remaining = MAX_CLOSURES;
    let mut best = None;
    let mut winner = RuinUndo::new();
    'search: while let Some(first) = prefix.next() {
        if !restrictions[0].allows(middle) || !control.edit() {
            break;
        }
        trail.push(access, d, middle, first);
        for end in 0..owners {
            if !control.poll() {
                break 'search;
            }
            if end == source
                || end == middle
                || !restrictions[1].allows(end)
                || crate::pinning::entity_is_pinned(d, access.descriptor_index(), end)
            {
                continue;
            }
            let mut suffix = JointPlacements::new(
                plan.removed.len() - split,
                access.list_len(d.working_solution(), end),
                gap,
            );
            while let Some(last) = suffix.next() {
                if !control.edit() {
                    break 'search;
                }
                trail.push(access, d, end, last);
                if !control.score() {
                    break 'search;
                }
                let score = d.calculate_score();
                if best.is_none_or(|old| score > old) {
                    best = Some(score);
                    winner.clear();
                    winner.extend_from_slice(&trail.placed);
                }
                trail.rewind(access, d, split);
                remaining -= 1;
                if remaining == 0 {
                    break 'search;
                }
            }
        }
        trail.rewind(access, d, 0);
    }
    trail.rewind(access, d, 0);
    if best.is_none() || !control.edit() {
        restore_unplaced(access, plan, &trail.placed, trail.values, d);
        return RuinUndo::new();
    }
    for unit in plan.units() {
        let positions: SmallVec<[usize; 4]> = winner[unit.clone()].iter().map(|p| p.1).collect();
        trail.push(access, d, winner[unit.start].0, &positions);
        if !control.poll() {
            trail.rewind(access, d, 0);
            restore_unplaced(access, plan, &trail.placed, trail.values, d);
            return RuinUndo::new();
        }
    }
    trail.placed
}
