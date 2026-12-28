//! Recompute the cost of deferring each remaining unit on the current solution.
use super::super::Control;
use super::{Director, GroupRuinPlan, JointSearch, ListRuinAccess, PlanningSolution, SmallVec};
use crate::list_groups::JointChoice;
use crate::list_groups::RegretValue;
use std::ops::Range;

const MAX_SCORES: usize = 512;

// Reserve room for all subsequent singleton regret
// rounds and descent before spending the allowance on the first stop.
fn owner_window(
    plan: &GroupRuinPlan,
    owners: &[usize],
    lengths: &[usize],
    placed: usize,
) -> (SmallVec<[usize; 16]>, Option<usize>) {
    let mut window = SmallVec::new();
    let n = plan.removed.len();
    if n != plan.unit_ends.len() || owners.is_empty() {
        return (window, None);
    }
    let probes = n.saturating_mul(n + 1) / 2;
    let mut gaps = if n == 1 {
        MAX_SCORES
    } else {
        (MAX_SCORES - 1 - super::descent::MAX_TRIALS) / probes
    };
    let start = owners.partition_point(|&e| e < plan.removed[0].0) + placed;
    if lengths.iter().any(|&len| len >= gaps) {
        // Share the probe across destinations. A long first route must not
        // hide a better short route (or vice versa). Give short routes their
        // full cost, then divide the remainder among longer routes.
        let count = owners.len().min((gaps / 2).max(1));
        window.extend((0..count).map(|offset| (start + offset) % owners.len()));
        window.sort_unstable_by_key(|&i| lengths[i]);
        let mut limit = None;
        for (rank, &i) in window.iter().enumerate() {
            let share = gaps / (count - rank);
            if lengths[i] >= share {
                limit = Some(share);
                break;
            }
            gaps -= lengths[i] + 1;
        }
        for i in &mut window {
            *i = owners[*i];
        }
        window.sort_unstable();
        return (window, limit);
    }
    for offset in 0..owners.len() {
        let i = (start + offset) % owners.len();
        if lengths[i] < gaps {
            window.push(owners[i]);
            gaps -= lengths[i] + 1;
        }
    }
    // Keep canonical ordering on ties.
    window.sort_unstable();
    (window, None)
}

pub(super) fn choose<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    plan: &GroupRuinPlan,
    d: &mut D,
    control: &mut impl Control,
    values: &mut [Option<A::Element>],
    gaps: &super::joint::PlacedGaps,
    owners: &[usize],
) -> Option<(Range<usize>, JointChoice<S::Score>)> {
    let lengths: SmallVec<[usize; 16]> = owners
        .iter()
        .take_while(|_| control.poll())
        .map(|&e| access.list_len(d.working_solution(), e))
        .collect();
    if lengths.len() != owners.len() {
        return None;
    }
    let (window, sample) = owner_window(
        plan,
        owners,
        &lengths,
        values.iter().filter(|v| v.is_none()).count(),
    );
    let targets = if window.is_empty() { owners } else { &window };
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
            gaps,
            targets,
            sample,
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
            scores: MAX_SCORES,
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
