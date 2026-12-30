//! Local descent over the repaired boundaries. All trial coordinates are
//! expressed in final list order, then lowered to the same insertion trail
//! used for replay. Untouched elements never change their relative order.
use super::super::{
    replay::{insert_members, unit_len},
    Control,
};
use super::{Director, GroupRuinPlan, ListRuinAccess, PlanningSolution, RuinUndo, SmallVec};

pub(super) const MAX_TRIALS: usize = 32;

fn lift(rows: &mut RuinUndo) {
    for i in 0..rows.len() {
        let (owner, pos, _) = rows[i];
        for (e, p, _) in &mut rows[..i] {
            if *e == owner && *p >= pos {
                *p += 1;
            }
        }
    }
}

fn valid_units(rows: &RuinUndo, plan: &GroupRuinPlan) -> bool {
    let mut start = 0;
    while start < rows.len() {
        let end = start + unit_len(&plan.unit_ends, rows[start].2);
        if rows[start..end].windows(2).any(|p| {
            p[0].0 != p[1].0
                || p[0].1 >= p[1].1
                || plan
                    .bounds
                    .max_member_gap()
                    .is_some_and(|gap| p[1].1 - p[0].1 - 1 > gap)
        }) {
            return false;
        }
        start = end;
    }
    true
}

// Later members to the left were absent at this member's insertion gap.
fn insertion_gap(rows: &RuinUndo, index: usize) -> usize {
    let (owner, pos, _) = rows[index];
    pos - rows[index + 1..]
        .iter()
        .filter(|&&(e, p, _)| e == owner && p < pos)
        .count()
}

fn lower(rows: &mut RuinUndo) {
    // Only the suffix still needs to be in final order.
    for i in 0..rows.len() {
        rows[i].1 = insertion_gap(rows, i);
    }
}

fn exchange(rows: &mut RuinUndo, i: usize, j: usize) {
    let (e, p, _) = rows[i];
    rows[i].0 = rows[j].0;
    rows[i].1 = rows[j].1;
    rows[j].0 = e;
    rows[j].1 = p;
}

mod regional;
#[cfg(test)]
mod tests;

type Run = SmallVec<[usize; 8]>;

fn run(rows: &RuinUndo, i: usize) -> Run {
    let (owner, start, _) = rows[i];
    (start..)
        .map_while(|p| rows.iter().position(|&(e, k, _)| (e, k) == (owner, p)))
        .collect()
}

fn swap_tails(next: &mut RuinUndo, left: &[usize], right: &[usize]) {
    let (owner, from, _) = next[left[0]];
    let (other, pos, _) = next[right[0]];
    for (offset, &idx) in left.iter().enumerate() {
        next[idx].0 = other;
        next[idx].1 = pos + offset;
    }
    for (offset, &idx) in right.iter().enumerate() {
        next[idx].0 = owner;
        next[idx].1 = from + offset;
    }
}

fn transfer(
    next: &mut RuinUndo,
    run: &[usize],
    (owner, from): (usize, usize),
    (target, position): (usize, usize),
    reverse: bool,
) {
    let width = run.len();
    for (e, p, _) in next.iter_mut() {
        if *e == owner && *p >= from + width {
            *p -= width;
        }
        if *e == target && *p >= position {
            *p += width;
        }
    }
    for (offset, &idx) in run.iter().enumerate() {
        next[idx].0 = target;
        next[idx].1 = position + if reverse { width - 1 - offset } else { offset };
    }
}

enum Edit<'a> {
    Exchange(usize, usize),
    SwapRuns(&'a [usize], &'a [usize]),
    Reverse(&'a [usize]),
    Transfer(&'a [usize], (usize, usize), (usize, usize), bool),
}

impl Edit<'_> {
    fn apply(&self, rows: &mut RuinUndo, undo: bool) {
        match *self {
            Self::Exchange(i, j) => exchange(rows, i, j),
            Self::SwapRuns(left, right) => swap_tails(rows, left, right),
            Self::Reverse(run) => {
                for k in 0..run.len() / 2 {
                    exchange(rows, run[k], run[run.len() - 1 - k]);
                }
            }
            // Run indices remain in original order even after a reversed transfer.
            Self::Transfer(run, src, dst, _) if undo => transfer(rows, run, dst, src, false),
            Self::Transfer(run, src, dst, reverse) => transfer(rows, run, src, dst, reverse),
        }
    }

    fn probe(
        &self,
        rows: &mut RuinUndo,
        plan: &GroupRuinPlan,
        score: impl FnOnce(&mut RuinUndo) -> Option<bool>,
    ) -> Option<bool> {
        // Every generated edit changes at least one final position. Check
        // grouped placements before spending an edit or touching the director.
        if plan.unit_ends.len() != rows.len() {
            self.apply(rows, false);
            let valid = valid_units(rows, plan);
            self.apply(rows, true);
            if !valid {
                return Some(false);
            }
        }
        score(rows)
    }
}

fn trial<S: PlanningSolution, D: Director<S>>(
    d: &mut D,
    control: &mut impl Control,
    best: &mut S::Score,
    mut replace: impl FnMut(&mut D, bool),
) -> Option<bool> {
    if !control.edit() {
        return None;
    }
    replace(d, false);
    let score = control.score().then(|| d.calculate_score());
    if let Some(gain) = score.filter(|&s| s > *best) {
        *best = gain;
        return Some(true);
    }
    replace(d, true);
    score.map(|_| false)
}

enum Probe {
    KeepSearching,
    NextBoundary,
}

pub(super) fn improve<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    destinations: &[usize],
    plan: &GroupRuinPlan,
    d: &mut D,
    control: &mut impl Control,
    values: &mut [Option<A::Element>],
    steps: &mut RuinUndo,
) {
    if steps.len() < 2 || !control.score() {
        return;
    }
    with_final_rows(steps, |rows| {
        search(access, destinations, plan, d, control, values, rows);
    });
}

fn with_final_rows(steps: &mut RuinUndo, visit: impl FnOnce(&mut RuinUndo)) {
    lift(steps);
    visit(steps);
    // Cancellation also returns the last accepted recipe to the caller.
    lower(steps);
}

fn search<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    destinations: &[usize],
    plan: &GroupRuinPlan,
    d: &mut D,
    control: &mut impl Control,
    values: &mut [Option<A::Element>],
    rows: &mut RuinUndo,
) {
    let mut best = d.calculate_score();
    if plan.regional {
        let lengths: SmallVec<[usize; 5]> = destinations
            .iter()
            .map(|&e| access.list_len(d.working_solution(), e))
            .collect();
        regional::search(plan, destinations, &lengths, rows, |pair, rows, edit| {
            if !control.poll() {
                return None;
            }
            trial::<S, _>(d, control, &mut best, |d, undo| {
                regional::replace(access, d, values, pair, rows, edit, undo);
            })
        });
        return;
    }
    let mut remaining = MAX_TRIALS;
    let mut pending: SmallVec<[usize; 8]> = (0..rows.len()).rev().collect();
    // A strict gain invalidates earlier pair comparisons. Revisit settled
    // partners without queuing every untouched route or probing a pair twice.
    let mut compared_score = best;
    let mut compared: SmallVec<[bool; 8]> = smallvec::smallvec![false; rows.len()];
    'boundary: while remaining > 0 && !pending.is_empty() {
        if plan.widen && (pending.len() == rows.len() || best > compared_score) {
            // Process each repaired run from its head. A late insertion can
            // precede the first one, whose shorter suffix would otherwise
            // consume the trial budget before the whole run gets a turn.
            pending.sort_unstable_by_key(|&idx| std::cmp::Reverse((rows[idx].0, rows[idx].1)));
        }
        let i = pending.pop().unwrap();
        if best > compared_score {
            compared.fill(false);
            compared_score = best;
        }
        compared[i] = true;
        // Widening adds cross-route gaps. Share the remaining trials among
        // pending boundaries so one long scan cannot crowd out later moves.
        let mut quota = if plan.widen {
            remaining.div_ceil(pending.len() + 1)
        } else {
            remaining
        };
        let count = rows.len();
        let partners = || (0..count).filter(|&j| !compared[j]);
        let (owner, from, _) = rows[i];
        let lengths: SmallVec<[usize; 8]> = rows
            .iter()
            .map(|&(e, _, _)| access.list_len(d.working_solution(), e))
            .collect();
        let len = lengths[i];
        // Reuse the legal, occupied owner set collected before regret repair.
        // Freeze the target lengths for this boundary before any probe.
        let mut targets = SmallVec::<[(usize, usize); 8]>::new();
        if plan.widen {
            // Pair exchanges run first. Spread the remaining probes across
            // the sorted legal owners instead of always taking a prefix.
            let current = destinations.binary_search(&owner).expect("repaired owner");
            let others = destinations.len() - 1;
            let samples = others.min(quota.saturating_sub(partners().count()));
            for rank in 0..samples {
                if !control.poll() {
                    return;
                }
                let index = if samples == 1 {
                    i % others
                } else {
                    rank * (others - 1) / (samples - 1)
                };
                let e = destinations[index + usize::from(index >= current)];
                targets.push((e, access.list_len(d.working_solution(), e)));
            }
        }
        let target_gaps = targets.iter().map(|&(_, length)| length + 1).sum::<usize>();
        let transfer_quota = quota.saturating_sub(partners().count());
        let mut attempt = |rows: &mut RuinUndo, edit: Edit<'_>| -> Option<Probe> {
            if quota == 0 {
                return Some(Probe::NextBoundary);
            }
            if !control.poll() {
                return None;
            }
            quota -= 1;
            remaining -= 1;
            if edit.probe(rows, plan, |rows| {
                trial::<S, _>(d, control, &mut best, |d, undo| {
                    let descriptor = access.descriptor_index();
                    for (index, &(owner, _, i)) in rows.iter().enumerate().rev() {
                        let pos = insertion_gap(rows, index);
                        d.before_variable_changed(descriptor, owner);
                        values[i] = Some(access.list_remove(d.working_solution_mut(), owner, pos));
                        d.after_variable_changed(descriptor, owner);
                    }
                    edit.apply(rows, undo);
                    lower(rows);
                    insert_members(access, &plan.unit_ends, rows, d, values);
                    lift(rows);
                })
            })? {
                for (idx, &(e, _, _)) in rows.iter().enumerate() {
                    if (e == owner || e == rows[i].0) && !pending.contains(&idx) {
                        pending.push(idx);
                    }
                }
                return Some(Probe::NextBoundary);
            }
            Some(Probe::KeepSearching)
        };
        for j in partners() {
            match attempt(rows, Edit::Exchange(i, j)) {
                None => return,
                Some(Probe::NextBoundary) => continue 'boundary,
                _ => {}
            }
        }
        // Longer reversals are legal only inside a contiguous run of
        // inserted elements. Reversing the original list would not replay.
        let left = run(rows, i);
        // Move only repaired runs. The untouched subsequences on both
        // owners stay ordered, so the resulting insertion recipe is exact.
        // Remove the run before measuring the insertion coordinate, even
        // on the same route. This also handles overlapping source and target.
        // Try the intact run on every destination before shortening it.
        // Interleave gaps so a single long route cannot spend all trials.
        let longest = targets.iter().map(|&(_, length)| length).max();
        for width in (1..=left.len()).rev() {
            // Reversing in place may lose even when reversing on transfer wins.
            // Sweep all destinations before changing orientation at a gap.
            let orientations = if width > 1 && plan.unit_ends.len() == count {
                2
            } else {
                1
            };
            let alternate_ends = target_gaps > transfer_quota / orientations;
            let cross = longest.into_iter().flat_map(|last| {
                (0..=last)
                    .flat_map(|offset| (0..orientations).map(move |order| (offset, order != 0)))
                    .flat_map(|(offset, reverse)| {
                        targets.iter().copied().filter_map(move |(target, length)| {
                            if offset > length {
                                return None;
                            }
                            let position = if !alternate_ends {
                                offset
                            } else if offset.is_multiple_of(2) {
                                offset / 2
                            } else {
                                length - offset / 2
                            };
                            Some((target, position, reverse))
                        })
                    })
            });
            let local = (width >= 2)
                .then_some(owner)
                .into_iter()
                .flat_map(|e| (0..=len - width).map(move |position| (e, position, false)));
            for (target, position, reverse) in cross.chain(local) {
                let same = target == owner;
                if same && position == from {
                    continue;
                }
                match attempt(
                    rows,
                    Edit::Transfer(&left[..width], (owner, from), (target, position), reverse),
                ) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => {}
                }
            }
        }
        for width in 4..=left.len() {
            match attempt(rows, Edit::Reverse(&left[..width])) {
                None => return,
                Some(Probe::NextBoundary) => continue 'boundary,
                _ => {}
            }
        }
        // Equal-length segment exchanges include repaired tails. Unequal
        // tails use the same insertion trail with translated endpoint offsets.
        for j in partners() {
            let (other, pos, _) = rows[j];
            let right = run(rows, j);
            for width in 2..=left.len().min(right.len()) {
                if owner == other && from.abs_diff(pos) < width {
                    break;
                }
                match attempt(rows, Edit::SwapRuns(&left[..width], &right[..width])) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => {}
                }
            }
            if other != owner
                && left.len() != right.len()
                && from + left.len() == len
                && pos + right.len() == lengths[j]
            {
                match attempt(rows, Edit::SwapRuns(&left, &right)) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => {}
                }
            }
        }
        for delta in 1..len {
            for to in [
                from.checked_sub(delta),
                from.checked_add(delta).filter(|&p| p < len),
            ]
            .into_iter()
            .flatten()
            {
                match attempt(
                    rows,
                    Edit::Transfer(&[i], (owner, from), (owner, to), false),
                ) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => {}
                }
            }
        }
    }
}
