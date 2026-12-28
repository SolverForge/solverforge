//! Local descent over the repaired boundaries. All trial coordinates are
//! expressed in final list order, then lowered to the same insertion trail
//! used for replay. Untouched elements never change their relative order.
use super::super::{
    replay::{insert_members, unit_len},
    Control,
};
use super::{
    final_positions_after_ordered_insertions, take_back_placements, Director, GroupRuinPlan,
    ListRuinAccess, PlanningSolution, RuinUndo, SmallVec,
};

pub(super) const MAX_TRIALS: usize = 32;

fn final_rows(steps: &RuinUndo) -> RuinUndo {
    steps
        .iter()
        .zip(final_positions_after_ordered_insertions(steps))
        .map(|(&(e, _, i), p)| (e, p, i))
        .collect()
}

/// Invert the shifts from each later insertion, last to first.
fn lower(rows: &mut RuinUndo, plan: &GroupRuinPlan) -> bool {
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
    for i in (0..rows.len()).rev() {
        let (owner, pos, _) = rows[i];
        for (e, p, _) in &mut rows[..i] {
            if *e == owner && *p > pos {
                *p -= 1;
            }
        }
    }
    true
}

fn relocate(rows: &mut RuinUndo, i: usize, to: usize) {
    let (owner, from, _) = rows[i];
    for (e, p, _) in rows.iter_mut() {
        if *e != owner {
            continue;
        }
        if from < *p && *p <= to {
            *p -= 1;
        } else if to <= *p && *p < from {
            *p += 1;
        }
    }
    rows[i].1 = to;
}

fn exchange(rows: &mut RuinUndo, i: usize, j: usize) {
    let (e, p, _) = rows[i];
    rows[i].0 = rows[j].0;
    rows[i].1 = rows[j].1;
    rows[j].0 = e;
    rows[j].1 = p;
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
    values: &mut SmallVec<[Option<A::Element>; 8]>,
    steps: &mut RuinUndo,
) {
    if steps.len() < 2 || !control.score() {
        return;
    }
    let mut best = d.calculate_score();
    let mut remaining = MAX_TRIALS;
    let mut pending: SmallVec<[usize; 8]> = (0..steps.len()).rev().collect();
    // A strict gain invalidates earlier pair comparisons. Revisit settled
    // partners without queuing every untouched route or probing a pair twice.
    let mut compared_score = best;
    let mut compared: SmallVec<[bool; 8]> = smallvec::smallvec![false; steps.len()];
    'boundary: while remaining > 0 && !pending.is_empty() {
        let rows = final_rows(steps);
        if plan.widen && (pending.len() == steps.len() || best > compared_score) {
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
        let count = steps.len();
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
        let alternate_ends = targets.iter().map(|&(_, length)| length + 1).sum::<usize>()
            > quota.saturating_sub(partners().count());
        let mut attempt = |mut next: RuinUndo| -> Option<Probe> {
            if quota == 0 {
                return Some(Probe::NextBoundary);
            }
            if !control.poll() {
                return None;
            }
            quota -= 1;
            remaining -= 1;
            if !lower(&mut next, plan) || next == *steps {
                return Some(Probe::KeepSearching);
            }
            if !control.edit() {
                return None;
            }
            take_back_placements(access, steps, values, d);
            insert_members(access, &plan.unit_ends, &next, d, values);
            if control.score() {
                let score = d.calculate_score();
                if score > best {
                    best = score;
                    for (idx, &(e, _, _)) in next.iter().enumerate() {
                        if (e == owner || e == next[i].0) && !pending.contains(&idx) {
                            pending.push(idx);
                        }
                    }
                    *steps = next;
                    return Some(Probe::NextBoundary);
                }
            }
            take_back_placements(access, &next, values, d);
            insert_members(access, &plan.unit_ends, steps, d, values);
            Some(Probe::KeepSearching)
        };
        for j in partners() {
            let mut next = RuinUndo::from_slice(&rows);
            exchange(&mut next, i, j);
            match attempt(next) {
                None => return,
                Some(Probe::NextBoundary) => continue 'boundary,
                _ => {}
            }
        }
        // Longer reversals are legal only inside a contiguous run of
        // inserted elements. Reversing the original list would not replay.
        let block = |start: usize| {
            let (e, p, _) = rows[start];
            (p..)
                .map_while(|pos| rows.iter().position(|&(o, k, _)| o == e && k == pos))
                .collect::<SmallVec<[usize; 8]>>()
        };
        let left = block(i);
        // Move only repaired runs. The untouched subsequences on both
        // owners stay ordered, so the resulting insertion recipe is exact.
        // Remove the run before measuring the insertion coordinate, even
        // on the same route. This also handles overlapping source and target.
        // Try the intact run on every destination before shortening it.
        // Interleave gaps so a single long route cannot spend all trials.
        let longest = targets.iter().map(|&(_, length)| length).max();
        for width in (1..=left.len()).rev() {
            let cross = longest.into_iter().flat_map(|last| {
                (0..=last).flat_map(|offset| {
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
                        Some((target, position))
                    })
                })
            });
            let local = (width >= 2)
                .then_some(owner)
                .into_iter()
                .flat_map(|e| (0..=len - width).map(move |position| (e, position)));
            for (target, position) in cross.chain(local) {
                let same = target == owner;
                if same && position == from {
                    continue;
                }
                let mut next = RuinUndo::from_slice(&rows);
                for (e, p, _) in &mut next {
                    if *e == owner && *p >= from + width {
                        *p -= width;
                    }
                    if *e == target && *p >= position {
                        *p += width;
                    }
                }
                for (offset, &idx) in left[..width].iter().enumerate() {
                    next[idx].0 = target;
                    next[idx].1 = position + offset;
                }
                match attempt(next) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => {}
                }
            }
        }
        for width in 4..=left.len() {
            let mut next = RuinUndo::from_slice(&rows);
            for k in 0..width / 2 {
                exchange(&mut next, left[k], left[width - 1 - k]);
            }
            match attempt(next) {
                None => return,
                Some(Probe::NextBoundary) => continue 'boundary,
                _ => {}
            }
        }
        // Equal-length segment exchanges include repaired tails. Unequal
        // tails use the same insertion trail with translated endpoint offsets.
        for j in partners() {
            let (other, pos, _) = rows[j];
            let right = block(j);
            for width in 2..=left.len().min(right.len()) {
                if owner == other && from.abs_diff(pos) < width {
                    break;
                }
                let mut next = RuinUndo::from_slice(&rows);
                for k in 0..width {
                    exchange(&mut next, left[k], right[k]);
                }
                match attempt(next) {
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
                let mut next = RuinUndo::from_slice(&rows);
                for (offset, &idx) in left.iter().enumerate() {
                    next[idx].0 = other;
                    next[idx].1 = pos + offset;
                }
                for (offset, &idx) in right.iter().enumerate() {
                    next[idx].0 = owner;
                    next[idx].1 = from + offset;
                }
                match attempt(next) {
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
                let mut next = RuinUndo::from_slice(&rows);
                relocate(&mut next, i, to);
                match attempt(next) {
                    None => return,
                    Some(Probe::NextBoundary) => continue 'boundary,
                    _ => {}
                }
            }
        }
    }
}
