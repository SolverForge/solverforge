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
mod schedule;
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
    // Undo restores incremental totals, not the score stored on the solution.
    d.working_solution_mut().set_score(Some(*best));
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
        let mut lengths: SmallVec<[usize; 5]> = destinations
            .iter()
            .map(|&e| access.list_len(d.working_solution(), e))
            .collect();
        regional::search(
            plan,
            destinations,
            &mut lengths,
            rows,
            |pair, rows, edit| {
                if !control.poll() {
                    return None;
                }
                trial::<S, _>(d, control, &mut best, |d, undo| {
                    regional::replace(access, d, values, pair, rows, edit, undo);
                })
            },
        );

        return;
    }
    let mut remaining = MAX_TRIALS;
    let mut boundaries = schedule::Boundaries::new(rows.len());
    let mut compared_score = best;
    'boundary: while remaining > 0 {
        let Some((i, partner_count)) = boundaries.next(rows, plan.widen, best > compared_score)
        else {
            break;
        };
        compared_score = best;
        let schedule::Boundaries { pending, compared } = &mut boundaries;
        // Widening adds cross-route gaps. Share the remaining trials among
        // pending boundaries so one long scan cannot crowd out later moves.
        let mut quota = if plan.widen {
            remaining.div_ceil(pending.len() + 1)
        } else {
            remaining
        };
        let count = rows.len();
        let (owner, from, _) = rows[i];
        let len = access.list_len(d.working_solution(), owner);
        // Reuse the legal, occupied owner set collected before regret repair.
        // Freeze the target lengths for this boundary before any probe.
        let mut targets = SmallVec::<[(usize, usize); 8]>::new();
        if plan.widen {
            // Pair exchanges run first. Spread the remaining probes across
            // the sorted legal owners instead of always taking a prefix.
            let current = destinations.binary_search(&owner).expect("repaired owner");
            let others = destinations.len() - 1;
            let samples = others.min(quota.saturating_sub(partner_count));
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
        let transfer_quota = quota.saturating_sub(partner_count);
        let mut attempt = |d: &mut D, rows: &mut RuinUndo, edit: Edit<'_>| -> Option<Probe> {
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
                    insert_members(access, &plan.unit_ends, rows, d, values, insertion_gap);
                })
            })? {
                schedule::revisit(pending, rows, owner, rows[i].0);
                return Some(Probe::NextBoundary);
            }
            Some(Probe::KeepSearching)
        };
        for j in (0..count).filter(|&j| compared[j].is_none()) {
            match attempt(d, rows, Edit::Exchange(i, j)) {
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
            let cross = longest.into_iter().flat_map(|last| {
                schedule::CrossGaps::new(
                    &targets,
                    last,
                    target_gaps,
                    transfer_quota,
                    width > 1 && plan.unit_ends.len() == count,
                )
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
                    d,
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
            match attempt(d, rows, Edit::Reverse(&left[..width])) {
                None => return,
                Some(Probe::NextBoundary) => continue 'boundary,
                _ => {}
            }
        }
        // Equal-length segment exchanges include repaired tails. Unequal
        // tails use the same insertion trail with translated endpoint offsets.
        for j in 0..count {
            let (partner, width) = compared[j].unwrap_or((0, 2));
            if i == j || i < partner {
                continue;
            }
            // Resume only the widths the other boundary did not try. Its
            // singleton swap does not settle a segment or an unequal tail.
            let first = if i == partner { width } else { 2 };
            let (other, pos, _) = rows[j];
            let right = run(rows, j);
            for width in first..=left.len().min(right.len()) {
                if owner == other && from.abs_diff(pos) < width {
                    break;
                }
                match attempt(d, rows, Edit::SwapRuns(&left[..width], &right[..width])) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => compared[i] = Some((j, width + 1)),
                }
            }
            if other != owner
                && left.len() != right.len()
                && from + left.len() == len
                && pos + right.len() == access.list_len(d.working_solution(), other)
            {
                match attempt(d, rows, Edit::SwapRuns(&left, &right)) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => {}
                }
            }
            compared[i] = Some((j + 1, 2));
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
                    d,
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
