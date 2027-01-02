//! Bounded displacement. A path owns its pending values until the last
//! link closes. Distinct owners prevent loops without pruning siblings.
use super::super::Control;
use super::{
    restore_unplaced, Director, GroupRuinPlan, ListRuinAccess, OwnerRestriction, PlanningSolution,
    RuinUndo, SmallVec,
};
use crate::list_groups::JointPlacements;

const MAX_CLOSURES: usize = 64;

#[cfg(test)]
mod tests;

mod winner;
use winner::Winner;

struct Trail<'a, E> {
    values: &'a mut SmallVec<[Option<E>; 8]>,
    placed: RuinUndo,
    winner: Winner,
}

impl<E> Trail<'_, E> {
    fn push<S: PlanningSolution, A: ListRuinAccess<S, Element = E>, D: Director<S>>(
        &mut self,
        access: &A,
        d: &mut D,
        owner: usize,
        first: usize,
        positions: impl Iterator<Item = usize>,
        control: &mut impl Control,
    ) -> bool {
        let mark = self.placed.len();
        let descriptor = access.descriptor_index();
        d.before_variable_changed(descriptor, owner);
        for (index, pos) in (first..).zip(positions) {
            if !control.poll() {
                d.after_variable_changed(descriptor, owner);
                self.rewind(access, d, mark);
                return false;
            }
            access.list_insert(
                d.working_solution_mut(),
                owner,
                pos,
                self.values[index].take().expect("pending member"),
            );
            self.placed.push((owner, pos, index));
        }
        d.after_variable_changed(descriptor, owner);
        true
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
                let entry @ (_, pos, index) = self.placed.pop().unwrap();
                self.winner.unwind(self.placed.len(), entry);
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
        winner: Winner::default(),
    };
    let mut search = Search {
        plan,
        restrictions,
        order: &[],
        won_on_path: false,
        remaining: MAX_CLOSURES,
        next_terminal: 0,
        no_spare: plan.unit_ends.len() >= 3
            && (0..access.entity_count(d.working_solution()))
                .take_while(|_| control.poll())
                .filter(|&e| !crate::pinning::entity_is_pinned(d, access.descriptor_index(), e))
                .nth(plan.unit_ends.len())
                .is_none(),
        best: None,
    };
    // Give the emitted order its entire original allowance. Only unused
    // closures fund other simple paths through the same frozen units.
    for &order in orders(plan.unit_ends.len()) {
        search.order = order;
        search.won_on_path = false;
        search.next_terminal = 0;
        if !search.visit(access, d, control, &mut trail, 0) || search.remaining == 0 {
            break;
        }
        debug_assert!(trail.placed.is_empty());
    }
    trail.replay(access, plan, d, control)
}

impl<E> Trail<'_, E> {
    fn replay<S: PlanningSolution, A: ListRuinAccess<S, Element = E>, D: Director<S>>(
        mut self,
        access: &A,
        plan: &GroupRuinPlan,
        d: &mut D,
        control: &mut impl Control,
    ) -> RuinUndo {
        debug_assert_eq!(self.winner.shared, 0);
        self.placed = std::mem::take(&mut self.winner.suffix);
        // Each unit lands on a distinct owner, so replay can restore the
        // recipe's member order without changing any insertion coordinate.
        if self.placed.windows(2).all(|pair| pair[0].2 > pair[1].2) {
            self.placed.reverse();
        } else {
            self.placed.sort_unstable_by_key(|entry| entry.2);
        }
        let mut applied = 0;
        if !self.placed.is_empty() && control.poll() {
            let descriptor = access.descriptor_index();
            'replay: for unit in plan.units() {
                if !control.edit() {
                    break;
                }
                let owner = self.placed[unit.start].0;
                d.before_variable_changed(descriptor, owner);
                for &(_, pos, index) in &self.placed[unit] {
                    if !control.poll() {
                        d.after_variable_changed(descriptor, owner);
                        break 'replay;
                    }
                    applied += 1;
                    let value = self.values[index].take().expect("pending member");
                    access.list_insert(d.working_solution_mut(), owner, pos, value);
                }
                d.after_variable_changed(descriptor, owner);
                if !control.poll() {
                    break;
                }
                if applied == self.placed.len() {
                    return self.placed;
                }
            }
        }
        self.placed.truncate(applied);
        self.rewind(access, d, 0);
        restore_unplaced(access, plan, &self.placed, self.values, d);
        RuinUndo::new()
    }
}

// Chain legality admits two to four distinct source owners. Keep the
// seed fixed and vary only the order of subsequent displacements.
fn orders(units: usize) -> &'static [&'static [usize]] {
    match units {
        2 => &[&[0, 1]],
        3 => &[&[0, 1, 2], &[0, 2, 1]],
        4 => &[
            &[0, 1, 2, 3],
            &[0, 1, 3, 2],
            &[0, 2, 1, 3],
            &[0, 2, 3, 1],
            &[0, 3, 1, 2],
            &[0, 3, 2, 1],
        ],
        _ => unreachable!("invalid chain depth"),
    }
}

enum Closure<'a> {
    Contiguous(usize),
    Joint(&'a [usize]),
}

struct Search<'a, Sc> {
    order: &'static [usize],
    won_on_path: bool,
    plan: &'a GroupRuinPlan,
    restrictions: &'a [OwnerRestriction],
    remaining: usize,
    next_terminal: usize,
    no_spare: bool,
    best: Option<Sc>,
}
impl<Sc: Copy + Ord> Search<'_, Sc> {
    fn unit(&self, depth: usize) -> std::ops::Range<usize> {
        let i = self.order[depth];
        let ends = &self.plan.unit_ends;
        let start = if i == 0 { 0 } else { usize::from(ends[i - 1]) };
        start..usize::from(ends[i])
    }

    // Intermediate links displace the next frozen unit. The last link
    // closes on an unused owner or fills the original vacancy. Every
    // return restores its caller's mark.
    fn visit<S: PlanningSolution<Score = Sc>, A: ListRuinAccess<S>, D: Director<S>>(
        &mut self,
        access: &A,
        d: &mut D,
        control: &mut impl Control,
        trail: &mut Trail<'_, A::Element>,
        depth: usize,
    ) -> bool {
        let mark = trail.placed.len();
        if depth + 1 == self.order.len() {
            return self.close(access, d, control, trail, depth);
        }
        let unit = self.unit(depth);
        let (owner, gap) = self.plan.removed[self.unit(depth + 1).start];
        if !control.poll() {
            return false;
        }
        if !self.restrictions[self.order[depth]].allows(owner)
            || crate::pinning::entity_is_pinned(d, access.descriptor_index(), owner)
        {
            // Only this branch is blocked; try the next parent placement.
            return true;
        }
        let width = unit.len();
        let len = access.list_len(d.working_solution(), owner);
        let gaps = self.plan.bounds.max_member_gap();
        // Count only siblings that can receive at least one closure. A
        // singleton has one placement per gap, regardless of group bounds.
        let count = if width == 1 {
            (len + 1).min(self.remaining)
        } else {
            let Ok(mut probe) =
                JointPlacements::new_controlled(width, len, gaps, || control.poll())
            else {
                return false;
            };
            let mut count = 0;
            while count < self.remaining {
                match probe.next_controlled(|| control.poll()) {
                    Err(()) => return false,
                    Ok(None) => break,
                    Ok(Some(_)) => {}
                }
                if !control.poll() {
                    return false;
                }
                count += 1;
            }
            count
        };
        let Ok(mut placements) =
            JointPlacements::new_controlled(width, len, gaps, || control.poll())
        else {
            return false;
        };
        // Preserve the displacement gap even when deeper handoffs get
        // only one trial. Otherwise a long route can exclude every cycle
        // that keeps the surrounding stops in their original positions.
        let vacancy = gap.min(len);
        let mut covered = false;
        for rank in 0..count {
            if !control.edit() {
                return false;
            }
            // Include the far endpoint even if the group has more legal
            // placements than the closure budget can accommodate.
            let reserved = if rank > 0 && rank + 1 == count {
                Some(len)
            } else if self.plan.unit_ends.len() >= 3
                && !covered
                && rank == count.saturating_sub(2)
                && (vacancy < len || count == 1)
            {
                Some(vacancy)
            } else {
                None
            };
            if let Some(start) = reserved {
                covered |= start == vacancy;
                if !trail.push(access, d, owner, unit.start, start..start + width, control) {
                    return false;
                }
            } else {
                let Ok(Some(positions)) = placements.next_controlled(|| control.poll()) else {
                    return false;
                };
                covered |= positions[0] == vacancy && JointPlacements::is_contiguous(positions);
                if !trail.push(
                    access,
                    d,
                    owner,
                    unit.start,
                    positions.iter().copied(),
                    control,
                ) {
                    return false;
                }
            }
            let share = self.remaining.div_ceil(count - rank);
            let reserve = self.remaining - share;
            self.remaining = share;
            let more = self.visit(access, d, control, trail, depth + 1);
            trail.rewind(access, d, mark);
            // Only a local quota may end this branch without stopping its
            // siblings. A denied edit or score must unwind the whole chain.
            let spent = self.remaining == 0;
            self.remaining += reserve;
            if !more && (!spent || reserve == 0) {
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
        let unit = self.unit(depth);
        let width = unit.len();
        let (source, gap) = self.plan.removed[0];
        // A two-link return is a swap only if both stops fill the original
        // vacancies. Widened singleton draws can reinsert elsewhere instead.
        let exchange = depth == 1
            && self.plan.widen
            && width == 1
            && mark == 1
            && self.restrictions[self.order[depth]].allows(source)
            && !crate::pinning::entity_is_pinned(d, access.descriptor_index(), source);
        let pivot = trail.placed[0].1;
        let displaced_gap = self.plan.removed[unit.start].1;
        let quota = self.remaining / 2;
        // Longer rotations can preserve every load when no spare route
        // can accept an extra unit. With a single trial left, reserve it
        // for the rotation only along the original vacancy path.
        let rotate = depth >= 2
            && self.restrictions[self.order[depth]].allows(source)
            && !crate::pinning::entity_is_pinned(d, access.descriptor_index(), source)
            && (self.no_spare || self.remaining > 1 || {
                let mut offset = 0;
                (0..depth).all(|i| {
                    let pos = trail.placed[offset].1;
                    offset += self.unit(i).len();
                    pos == self.plan.removed[self.unit(i + 1).start].1
                })
            });
        let mut score = |d: &mut D, control: &mut C, owner, placement: Closure<'_>| {
            if !control.edit() {
                return false;
            }
            match placement {
                Closure::Contiguous(start) => {
                    if !trail.push(access, d, owner, unit.start, start..start + width, control) {
                        return false;
                    }
                }
                Closure::Joint(positions) => {
                    if !trail.push(
                        access,
                        d,
                        owner,
                        unit.start,
                        positions.iter().copied(),
                        control,
                    ) {
                        return false;
                    }
                }
            }
            let allowed = control.score();
            if allowed {
                let score = d.calculate_score();
                // Keep earlier displacement orders on ties. Within an order,
                // prefer open transfers, then the canonical insertion trail.
                if self.best.is_none_or(|old| {
                    score > old
                        || (score == old
                            && self.won_on_path
                            && trail.winner.prefers(&trail.placed, source))
                }) {
                    self.best = Some(score);
                    self.won_on_path = true;
                    trail.winner.select(trail.placed.len());
                }
                self.remaining -= 1;
            }
            trail.rewind(access, d, mark);
            allowed && self.remaining != 0
        };
        // A single long route can consume every closure. Give each legal
        // destination a contiguous insertion at both ends before its interior.
        let mut interiors: SmallVec<[(usize, usize); 8]> = SmallVec::new();
        if exchange && quota > 0 {
            // Keep at least half the branch budget for open transfers.
            let len = access.list_len(d.working_solution(), source);
            let first = (gap + pivot + 1) % (len + 1);
            let mut left = quota;
            for pos in (first..=len).chain(0..first) {
                // Reject the ordinary swap as an attempted edit, not a
                // scored closure. Other positions still get their quota.
                if pos == gap && pivot == displaced_gap {
                    if !control.edit() {
                        return false;
                    }
                    continue;
                }
                if !score(d, control, source, Closure::Contiguous(pos)) {
                    return false;
                }
                left -= 1;
                if left == 0 {
                    break;
                }
            }
        }
        if rotate {
            let start = gap.min(access.list_len(d.working_solution(), source));
            if !score(d, control, source, Closure::Contiguous(start)) {
                return false;
            }
            if self.no_spare {
                return true;
            }
        }
        // Resume after the last legal terminal so one-shot siblings rotate owners.
        let count = access.entity_count(d.working_solution());
        let start = self.next_terminal;
        // Chain emission requires every member of a unit to share its source.
        let removed = &self.plan.removed;
        for owner in (start..count).chain(0..start) {
            if !control.poll() {
                return false;
            }
            if !self.restrictions[self.order[depth]].allows(owner)
                || self.plan.units().any(|unit| removed[unit.start].0 == owner)
                || crate::pinning::entity_is_pinned(d, access.descriptor_index(), owner)
            {
                continue;
            }
            let len = access.list_len(d.working_solution(), owner);
            self.next_terminal = owner + 1;
            for start in [0, len] {
                if !score(d, control, owner, Closure::Contiguous(start)) {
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
            let Ok(mut placements) = JointPlacements::new_controlled(
                width,
                len,
                self.plan.bounds.max_member_gap(),
                || control.poll(),
            ) else {
                return false;
            };
            // Skip the first contiguous placement. The last starts at len.
            if placements.next_controlled(|| control.poll()).is_err() {
                return false;
            }
            loop {
                let Ok(next) = placements.next_controlled(|| control.poll()) else {
                    return false;
                };
                let Some(positions) = next else {
                    break;
                };
                if positions[0] == len {
                    break;
                }
                if !score(d, control, owner, Closure::Joint(positions)) {
                    return false;
                }
            }
        }
        true
    }
}
