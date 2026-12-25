//! Recompute the cost of deferring each remaining unit on the current solution.
use super::super::Control;
use super::{Director, GroupRuinPlan, JointSearch, ListRuinAccess, PlanningSolution, SmallVec};
use crate::list_groups::JointChoice;
use crate::list_groups::RegretValue;
use std::ops::Range;

pub(super) fn choose<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    plan: &GroupRuinPlan,
    d: &mut D,
    control: &mut impl Control,
    values: &mut [Option<A::Element>],
    owners: &[usize],
) -> Option<(Range<usize>, JointChoice<S::Score>)> {
    let lengths: SmallVec<[usize; 16]> = owners
        .iter()
        .take_while(|_| control.poll())
        .map(|&e| access.list_len(d.working_solution(), e))
        .collect();
    let mut winner = None;
    let mut rank = None;
    for unit in plan.units() {
        if !control.poll() {
            return None;
        }
        if values[unit.start].is_none() {
            continue;
        }
        let JointSearch::Done {
            best: Some(choice),
            second,
        } = super::probe(
            access,
            plan,
            d,
            control,
            values,
            unit.clone(),
            owners,
            |owner| lengths[owners.binary_search(&owner).unwrap()],
        )
        else {
            return None;
        };
        let key = RegretValue::new(choice.score, second);
        if rank.is_none_or(|old| key.compare(old).is_gt()) {
            rank = Some(key);
            winner = Some((unit, choice));
        }
    }
    winner
}
/// A local ceiling rejects this repair only. Parent exhaustion still stops
/// the outer evaluator. Rollback never goes through these counters.
pub(super) struct Allowance<'a, C> {
    parent: &'a mut C,
    edits: usize,
    scores: usize,
    exhausted: bool,
}
impl<'a, C> Allowance<'a, C> {
    pub(super) fn new(parent: &'a mut C) -> Self {
        Self {
            parent,
            edits: 640,
            scores: 512,
            exhausted: false,
        }
    }
}
impl<C: Control> Control for Allowance<'_, C> {
    fn poll(&mut self) -> bool {
        !self.exhausted && self.parent.poll()
    }
    fn score(&mut self) -> bool {
        self.exhausted |= self.scores == 0;
        if self.exhausted {
            return false;
        }
        self.scores -= 1;
        self.parent.score()
    }
    fn edit(&mut self) -> bool {
        self.exhausted |= self.edits == 0;
        if self.exhausted {
            return false;
        }
        self.edits -= 1;
        self.parent.edit()
    }
}
