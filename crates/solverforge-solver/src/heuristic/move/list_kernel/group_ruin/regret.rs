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
) -> ([&'a [usize]; 2], Option<usize>) {
    let n = plan.removed.len();
    if n != plan.unit_ends.len() || owners.is_empty() {
        return ([owners, &[]], None);
    }
    let probes = n.saturating_mul(n + 1) / 2;
    let mut gaps = if n == 1 {
        MAX_SCORES
    } else {
        (MAX_SCORES - 1 - super::descent::MAX_TRIALS) / probes
    };
    if lengths.iter().map(|&len| len + 1).sum::<usize>() <= gaps {
        return ([owners, &[]], None);
    }
    // Reserve endpoints before sampling interiors, even when each route
    // fits individually. Short routes return their unused share.
    let start = (owners.partition_point(|&e| e < plan.removed[0].0) + placed) % owners.len();
    let count = owners.len().min((gaps / 2).max(1));
    let mut window = SmallVec::<[usize; MAX_SCORES / 2]>::new();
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
    // Probe the low owner IDs first even when sampling started in the suffix.
    let end = start + count;
    let targets: [&[usize]; 2] = if count == owners.len() {
        [owners, &[]]
    } else if end <= owners.len() {
        [&owners[start..end], &[]]
    } else {
        [&owners[..end - owners.len()], &owners[start..]]
    };
    (targets, limit)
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
    let (targets, sample) = owner_window(
        plan,
        owners,
        &lengths,
        values.iter().filter(|v| v.is_none()).count(),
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
        let result = probe_window(targets, plan.regional, |destinations| {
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
        });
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

// Only singleton windows can wrap. Keep a multi-member shortlist global,
// and let regional regret compare routes rather than gaps on the same route.
fn probe_window<Sc: Copy + Ord>(
    targets: [&[usize]; 2],
    distinct_routes: bool,
    mut probe: impl FnMut(&[usize]) -> JointSearch<Sc>,
) -> JointSearch<Sc> {
    if !distinct_routes && targets[1].is_empty() {
        return probe(targets[0]);
    }
    let mut best: Option<JointChoice<Sc>> = None;
    let mut second = None;
    let width = if distinct_routes { 1 } else { usize::MAX };
    for batch in targets.into_iter().flat_map(|slice| slice.chunks(width)) {
        let JointSearch::Done {
            best: candidate,
            second: runner_up,
        } = probe(batch)
        else {
            return JointSearch::Interrupted;
        };
        let Some(choice) = candidate else { continue };
        if best.as_ref().is_none_or(|old| choice.score > old.score) {
            second = best.replace(choice).map(|previous| previous.score);
            if !distinct_routes {
                second = second.max(runner_up);
            }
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
