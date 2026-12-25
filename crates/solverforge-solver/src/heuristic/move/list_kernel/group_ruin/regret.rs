//! Recompute the cost of deferring each remaining unit on the current solution.
use super::super::Control;
use super::{Director, GroupRuinPlan, JointSearch, ListRuinAccess, PlanningSolution, SmallVec};
use crate::list_groups::JointChoice;
use solverforge_core::score::Score;
use std::ops::Range;

// A sole placement precedes a choice. Compare gaps at the first differing
// level without subtracting in the score's storage type.
fn priority<Sc: Score>(best: Sc, second: Option<Sc>) -> (bool, usize, i128) {
    let Some(other) = second else {
        return (true, 0, 0);
    };
    for i in 0..Sc::levels_count() {
        let gap = i128::from(best.level_number(i)) - i128::from(other.level_number(i));
        if gap != 0 {
            return if gap > 0 {
                (false, Sc::levels_count() - i, gap)
            } else {
                (false, 0, 0)
            };
        }
    }
    (false, 0, 0)
}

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
        let key = priority(choice.score, second);
        if rank.is_none_or(|old| key > old) {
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
