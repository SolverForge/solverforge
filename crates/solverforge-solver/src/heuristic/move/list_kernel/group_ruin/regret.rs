//! Recompute the cost of deferring each remaining unit on the current solution.
use super::super::Control;
use super::{Director, GroupRuinPlan, JointSearch, ListRuinAccess, PlanningSolution, SmallVec};
use crate::list_groups::JointChoice;
use crate::list_groups::RegretValue;
use crate::list_placement::OwnerRestriction;
use std::ops::Range;

const MAX_SCORES: usize = 512;
const MAX_EDITS: usize = 640;

struct OwnerWindow<'a> {
    targets: [&'a [usize]; 2],
    measured: [&'a [usize]; 2],
    lengths: SmallVec<[usize; 16]>,
    sample: Option<usize>,
}

impl OwnerWindow<'_> {
    fn length(&self, owner: usize) -> usize {
        let [first, second] = self.measured;
        let index = first
            .binary_search(&owner)
            .unwrap_or_else(|_| first.len() + second.binary_search(&owner).unwrap());
        self.lengths[index]
    }
}

fn owner_window<'a>(
    plan: &GroupRuinPlan,
    owners: &'a [usize],
    placed: usize,
    mut length: impl FnMut(usize) -> Option<usize>,
) -> Option<OwnerWindow<'a>> {
    let n = plan.removed.len();
    let singleton = n == plan.unit_ends.len() && !owners.is_empty();
    // Each unsampled owner attempts at least one edit. Keep the first
    // denied attempt in the length cache. Pass all targets to the search
    // so the owner count still selects the same shortlist strategy.
    let measured = if singleton {
        owners
    } else {
        &owners[..owners.len().min(MAX_EDITS + 1)]
    };
    let mut window = OwnerWindow {
        targets: [owners, &[]],
        measured: [measured, &[]],
        lengths: SmallVec::new(),
        sample: None,
    };
    // Reserve room for subsequent singleton rounds and descent.
    let mut gaps = if n <= 1 {
        MAX_SCORES
    } else {
        let probes = n.saturating_mul(n + 1) / 2;
        (MAX_SCORES - 1 - super::descent::MAX_TRIALS) / probes
    };
    let count = owners.len().min((gaps / 2).max(1));
    let mut start = 0;
    if singleton && count < owners.len() {
        start = (owners.partition_point(|&e| e < plan.removed[0].0) + placed) % owners.len();
        let end = start + count;
        // Probe low owner IDs first even when sampling started in the suffix.
        window.targets = if end <= owners.len() {
            [&owners[start..end], &[]]
        } else {
            [&owners[..end - owners.len()], &owners[start..]]
        };
        // Even an empty route needs one gap. When all routes cannot fit,
        // only the sampled routes need their lengths read or retained.
        if owners.len() > gaps {
            window.measured = window.targets;
            start = 0;
        }
    }
    for &owner in window.measured.into_iter().flatten() {
        window.lengths.push(length(owner)?);
    }
    if !singleton || window.lengths.iter().map(|&len| len + 1).sum::<usize>() <= gaps {
        if window.measured[0].len() == owners.len() {
            window.targets = window.measured;
        }
        return Some(window);
    }
    // Short routes return their unused share before sampling interiors.
    let lengths = &window.lengths;
    let mut order = SmallVec::<[usize; MAX_SCORES / 2]>::new();
    order.extend((0..count).map(|offset| (start + offset) % lengths.len()));
    order.sort_unstable_by_key(|&i| lengths[i]);
    for (rank, &i) in order.iter().enumerate() {
        let share = gaps / (count - rank);
        if lengths[i] >= share {
            window.sample = Some(share);
            break;
        }
        gaps -= lengths[i] + 1;
    }
    Some(window)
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
    let window = owner_window(
        plan,
        owners,
        values.iter().filter(|v| v.is_none()).count(),
        |owner| {
            control
                .poll()
                .then(|| access.list_len(d.working_solution(), owner))
        },
    )?;
    let mut winner = None;
    let mut rank = None;
    for unit in plan.units() {
        if !control.poll() {
            return None;
        }
        if values[unit.start].is_none() {
            continue;
        }
        // Earlier placements can change a held member's owner binding.
        // Resolve it before any trial mutates the working lists.
        let mut restriction = OwnerRestriction::Unrestricted;
        if access.has_owner_binding() {
            let solution = d.working_solution();
            let count = access.entity_count(solution);
            for member in &values[unit.start..unit.end] {
                if !control.poll() {
                    return None;
                }
                restriction =
                    restriction.and(access.owner_restriction(solution, count, member.as_ref()?));
            }
        }
        let (targets, fixed_length) = match restriction {
            OwnerRestriction::Unrestricted => (window.targets, None),
            OwnerRestriction::Invalid => return None,
            OwnerRestriction::Fixed(owner) => {
                // A fixed owner may lie outside the rotating sample, but must
                // still be a permitted destination for this repair.
                let index = owners.binary_search(&owner).ok()?;
                let length = access.list_len(d.working_solution(), owner);
                ([&owners[index..=index], &[][..]], Some(length))
            }
        };
        let result = probe_window(targets, plan.regional, |destinations| {
            super::probe(
                access,
                plan,
                d,
                control,
                &mut values[unit.start..unit.end],
                gaps,
                destinations,
                window.sample,
                |owner| fixed_length.unwrap_or_else(|| window.length(owner)),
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
            edits: MAX_EDITS,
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
