//! Recompute the cost of deferring each remaining unit on the current solution.
use super::super::Control;
use super::{Director, GroupRuinPlan, JointSearch, ListRuinAccess, PlanningSolution, SmallVec};
use crate::list_groups::JointChoice;
use crate::list_groups::RegretValue;
use std::ops::Range;

const MAX_SCORES: usize = 512;

// Reserve room for all subsequent singleton regret
// rounds and descent before spending the allowance on the first stop.
fn owner_window<'a>(
    plan: &GroupRuinPlan,
    owners: &'a [usize],
    lengths: &[usize],
    placed: usize,
    window: &'a mut SmallVec<[usize; 16]>,
) -> (&'a [usize], Option<usize>) {
    window.clear();
    let n = plan.removed.len();
    if n != plan.unit_ends.len() || owners.is_empty() {
        return (owners, None);
    }
    let probes = n.saturating_mul(n + 1) / 2;
    let mut gaps = if n == 1 {
        MAX_SCORES
    } else {
        (MAX_SCORES - 1 - super::descent::MAX_TRIALS) / probes
    };
    if lengths.iter().map(|&len| len + 1).sum::<usize>() <= gaps {
        return (owners, None);
    }
    // Reserve endpoints before sampling interiors, even when each route
    // fits individually. Short routes return their unused share.
    let start = (owners.partition_point(|&e| e < plan.removed[0].0) + placed) % owners.len();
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
    // Rank by length, but probe in owner order. Only a wrapped subset
    // needs a separate contiguous slice of owner IDs.
    if count == owners.len() {
        return (owners, limit);
    }
    if start + count <= owners.len() {
        return (&owners[start..start + count], limit);
    }
    for i in window.iter_mut() {
        *i = owners[*i];
    }
    window.sort_unstable();
    (window, limit)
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
    let mut window = SmallVec::new();
    let (targets, sample) = owner_window(
        plan,
        owners,
        &lengths,
        values.iter().filter(|v| v.is_none()).count(),
        &mut window,
    );
    let mut winner = None;
    let mut rank = None;
    for unit in plan.units() {
        if !control.poll() {
            return None;
        }
        if values[unit.start].is_none() {
            continue;
        }
        let mut probe = |destinations: &[usize]| {
            super::probe(
                access,
                plan,
                d,
                control,
                &mut values[unit.start..unit.end],
                gaps,
                destinations,
                sample,
                |owner| lengths[owners.binary_search(&owner).unwrap()],
            )
        };
        let result = if plan.regional {
            distinct_routes(targets, probe)
        } else {
            probe(targets)
        };
        let JointSearch::Done {
            best: Some(choice),
            second,
        } = result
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

#[cfg(test)]
mod tests;

// Another gap in the same route cannot replace a lost capacity opportunity.
// Compare each route's best gap, keeping the earliest on ties.
fn distinct_routes<Sc: Copy + Ord>(
    targets: &[usize],
    mut probe: impl FnMut(&[usize]) -> JointSearch<Sc>,
) -> JointSearch<Sc> {
    let mut best: Option<JointChoice<Sc>> = None;
    let mut second = None;
    for owner in targets {
        let JointSearch::Done {
            best: candidate, ..
        } = probe(std::slice::from_ref(owner))
        else {
            return JointSearch::Interrupted;
        };
        let Some(choice) = candidate else { continue };
        if best.as_ref().is_none_or(|old| choice.score > old.score) {
            second = best.replace(choice).map(|previous| previous.score);
        } else {
            second = second.max(Some(choice.score));
        }
    }
    JointSearch::Done { best, second }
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
