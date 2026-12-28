//! Bounded displacement. A path owns its pending values until the last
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
    let mut trail = Trail {
        values,
        placed: RuinUndo::new(),
    };
    let mut search = Search {
        plan,
        restrictions,
        remaining: MAX_CLOSURES,
        best: None,
        winner: RuinUndo::new(),
    };
    search.visit(access, d, control, &mut trail, 0);
    debug_assert!(trail.placed.is_empty());
    let winner = search.winner;
    if winner.is_empty() || !control.poll() {
        restore_unplaced(access, plan, &trail.placed, trail.values, d);
        return RuinUndo::new();
    }
    for unit in plan.units() {
        if !control.edit() {
            trail.rewind(access, d, 0);
            restore_unplaced(access, plan, &trail.placed, trail.values, d);
            return RuinUndo::new();
        }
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
struct Search<'a, Sc> {
    plan: &'a GroupRuinPlan,
    restrictions: &'a [OwnerRestriction],
    remaining: usize,
    best: Option<Sc>,
    winner: RuinUndo,
}
impl<Sc: Copy + Ord> Search<'_, Sc> {
    // Intermediate links displace the next frozen unit. The last link
    // closes on an unused owner. Every return restores its caller's mark.
    fn visit<S: PlanningSolution<Score = Sc>, A: ListRuinAccess<S>, D: Director<S>>(
        &mut self,
        access: &A,
        d: &mut D,
        control: &mut impl Control,
        trail: &mut Trail<'_, A::Element>,
        depth: usize,
    ) -> bool {
        let mark = trail.placed.len();
        let end = usize::from(self.plan.unit_ends[depth]);
        let next = self.plan.removed.get(end).map(|p| p.0);
        let Some(owner) = next else {
            return self.close(access, d, control, trail, depth);
        };
        if !control.poll() {
            return false;
        }
        if !self.restrictions[depth].allows(owner)
            || crate::pinning::entity_is_pinned(d, access.descriptor_index(), owner)
        {
            // Only this branch is blocked; try the next parent placement.
            return true;
        }
        let mut placements = JointPlacements::new(
            end - mark,
            access.list_len(d.working_solution(), owner),
            self.plan.bounds.max_member_gap(),
        );
        while let Some(positions) = placements.next() {
            if !control.edit() {
                return false;
            }
            trail.push(access, d, owner, positions);
            let more = self.visit(access, d, control, trail, depth + 1);
            trail.rewind(access, d, mark);
            if !more {
                return false;
            }
        }
        true
    }

    fn close<S: PlanningSolution<Score = Sc>, A: ListRuinAccess<S>, D: Director<S>, C: Control>(
        &mut self,
        access: &A,
        d: &mut D,
        control: &mut C,
        trail: &mut Trail<'_, A::Element>,
        depth: usize,
    ) -> bool {
        let mark = trail.placed.len();
        let width = self.plan.removed.len() - mark;
        let mut score = |d: &mut D, control: &mut C, owner, positions: &[usize]| {
            if !control.edit() {
                return false;
            }
            trail.push(access, d, owner, positions);
            let allowed = control.score();
            if allowed {
                let score = d.calculate_score();
                // Preserve canonical ties even though endpoints run first.
                if self
                    .best
                    .is_none_or(|old| score > old || (score == old && trail.placed < self.winner))
                {
                    self.best = Some(score);
                    self.winner.clear();
                    self.winner.extend_from_slice(&trail.placed);
                }
                self.remaining -= 1;
            }
            trail.rewind(access, d, mark);
            allowed && self.remaining != 0
        };
        // A single long route can consume every closure. Give each legal
        // destination a contiguous insertion at both ends before its interior.
        let mut interiors: SmallVec<[(usize, usize); 8]> = SmallVec::new();
        let mut positions = SmallVec::<[usize; 4]>::new();
        for owner in 0..access.entity_count(d.working_solution()) {
            if !control.poll() {
                return false;
            }
            if !self.restrictions[depth].allows(owner)
                || self.plan.removed.iter().any(|p| p.0 == owner)
                || crate::pinning::entity_is_pinned(d, access.descriptor_index(), owner)
            {
                continue;
            }
            let len = access.list_len(d.working_solution(), owner);
            for start in [0, len] {
                positions.clear();
                positions.extend(start..start + width);
                if !score(d, control, owner, &positions) {
                    return false;
                }
                if len == 0 {
                    break;
                }
            }
            if len > 1 || (len == 1 && width > 1) {
                interiors.push((owner, len));
            }
        }
        for (owner, len) in interiors {
            let mut placements =
                JointPlacements::new(width, len, self.plan.bounds.max_member_gap());
            // Skip the first contiguous placement. The last starts at len.
            let _ = placements.next();
            while let Some(positions) = placements.next() {
                if positions[0] == len {
                    break;
                }
                if !score(d, control, owner, positions) {
                    return false;
                }
            }
        }
        true
    }
}
