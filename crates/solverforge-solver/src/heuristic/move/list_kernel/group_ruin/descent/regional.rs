//! Round-robin over repaired owner pairs. A pair's depth is the next
//! gap rank around its changed boundary; settled pairs have no depth.
use super::{
    insertion_gap, run, Director, Edit, GroupRuinPlan, ListRuinAccess, PlanningSolution, RuinUndo,
    MAX_TRIALS,
};

const OWNERS: usize = 5;
// Visit the centre first, then alternate sides until one side runs out.
fn gap(center: usize, last: usize, rank: usize) -> usize {
    let paired = center.min(last - center) * 2;
    if rank > paired {
        if center < last - center {
            rank
        } else {
            last - rank
        }
    } else if rank.is_multiple_of(2) {
        center + rank / 2
    } else {
        center - rank.div_ceil(2)
    }
}

/// Regional trials only move singleton placements within this pair. Undoing
/// their insertions in reverse leaves each earlier gap at its recorded index.
pub(super) fn replace<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    d: &mut D,
    values: &mut [Option<A::Element>],
    [a, b]: [usize; 2],
    rows: &mut RuinUndo,
    edit: &Edit<'_>,
    undo: bool,
) {
    let descriptor = access.descriptor_index();
    d.before_variable_changed(descriptor, a);
    if a != b {
        d.before_variable_changed(descriptor, b);
    }
    let solution = d.working_solution_mut();
    for (index, &(owner, _, i)) in rows.iter().enumerate().rev() {
        if owner == a || owner == b {
            let pos = insertion_gap(rows, index);
            values[i] = Some(access.list_remove(solution, owner, pos));
        }
    }
    edit.apply(rows, undo);
    for (index, &(owner, _, i)) in rows.iter().enumerate() {
        if owner == a || owner == b {
            let pos = insertion_gap(rows, index);
            access.list_insert(
                solution,
                owner,
                pos,
                values[i].take().expect("placement belongs to this pair"),
            );
        }
    }
    d.after_variable_changed(descriptor, a);
    if a != b {
        d.after_variable_changed(descriptor, b);
    }
}

pub(super) fn search(
    plan: &GroupRuinPlan,
    owners: &[usize],
    lengths: &[usize],
    rows: &mut RuinUndo,
    mut score: impl FnMut([usize; 2], &mut RuinUndo, &Edit<'_>) -> Option<bool>,
) {
    let mut retained = [0; OWNERS];
    for (a, &e) in owners.iter().enumerate() {
        retained[a] = lengths[a] - rows.iter().filter(|r| r.0 == e).count();
    }
    let n = owners.len();
    let pairs = || (0..n).flat_map(|a| (a..n).map(move |b| (a, b)));
    let mut depth = [[Some(0usize); OWNERS]; OWNERS];
    let mut remaining = MAX_TRIALS;

    while remaining > 0 {
        let Some((rank, a, b)) = pairs()
            .filter_map(|(a, b)| depth[a][b].map(|rank| (rank, a, b)))
            .min()
        else {
            break;
        };
        let mut more = false;
        let outcome = visit(
            rows,
            plan,
            [(owners[a], retained[a]), (owners[b], retained[b])],
            rank,
            &mut more,
            |rows, edit| {
                if remaining == 0 {
                    return None;
                }
                remaining -= 1;
                edit.probe(rows, plan, |rows| {
                    score([owners[a], owners[b]], rows, &edit)
                })
            },
        );
        match outcome {
            None => break,
            Some(false) => depth[a][b] = more.then_some(rank + 1),
            Some(true) => {
                for (i, j) in pairs() {
                    if i == a || i == b || j == a || j == b {
                        depth[i][j] = Some(0);
                    }
                }
            }
        }
    }
}

fn visit(
    rows: &mut RuinUndo,
    plan: &GroupRuinPlan,
    pair: [(usize, usize); 2],
    rank: usize,
    more: &mut bool,
    mut attempt: impl FnMut(&mut RuinUndo, Edit<'_>) -> Option<bool>,
) -> Option<bool> {
    let same = pair[0].0 == pair[1].0;
    for side in 0..if same { 1 } else { 2 } {
        let (owner, base) = pair[side];
        let (target, other) = pair[1 - side];
        let count = |e| rows.iter().filter(|r| r.0 == e).count();
        let len = base + count(owner);
        let dest_len = other + count(target);
        // If no insertion landed here, target the hole left by removal.
        let anchor = rows
            .iter()
            .filter(|r| r.0 == target)
            .map(|r| r.1)
            .min()
            .or_else(|| {
                plan.removed
                    .iter()
                    .filter(|r| r.0 == target)
                    .map(|r| r.1)
                    .min()
            })
            .unwrap();
        for i in 0..rows.len() {
            let (e, from, _) = rows[i];
            if e != owner {
                continue;
            }
            let left = run(rows, i);
            if rank == 0 && side == 0 {
                for j in 0..rows.len() {
                    let (f, pos, _) = rows[j];
                    if f != target || (same && pos <= from) {
                        continue;
                    }
                    // Adjacent repaired stops can also trade places by either
                    // singleton transfer. Keep the first proposal in row order:
                    // a right-hand stop seen first already moved left at rank 0.
                    if same && pos == from + 1 && j < i {
                        continue;
                    }
                    if attempt(rows, Edit::Exchange(i, j))? {
                        return Some(true);
                    }
                    // Only exchange tails made entirely of reinserted stops.
                    if !same && from + left.len() == len {
                        let right = run(rows, j);
                        if pos + right.len() == dest_len
                            && left.len() + right.len() > 2
                            && attempt(rows, Edit::SwapRuns(&left, &right))?
                        {
                            return Some(true);
                        }
                    }
                }
            }
            // Widths two and three reverse by a single endpoint swap.
            if same && rank == 0 {
                for width in 4..=left.len() {
                    if attempt(rows, Edit::Reverse(&left[..width]))? {
                        return Some(true);
                    }
                }
            }
            for width in (1..=left.len()).rev() {
                let last = if same { len - width } else { dest_len };
                let offset = rank + usize::from(same);
                if offset > last {
                    continue;
                }
                *more |= offset < last;
                let position = gap(if same { from } else { anchor }, last, offset);
                if same && width == 1 {
                    // Moving right over a repaired neighbor repeats an exchange.
                    // Moving left is new only if the neighbor has not run yet.
                    if (position == from + 1 && left.len() > 1)
                        || (position + 1 == from
                            && rows[..i]
                                .iter()
                                .any(|&(e, p, _)| e == owner && p == position))
                    {
                        continue;
                    }
                }
                for reverse in [false, true] {
                    if reverse && width == 1 {
                        break;
                    }
                    if attempt(
                        rows,
                        Edit::Transfer(&left[..width], (owner, from), (target, position), reverse),
                    )? {
                        return Some(true);
                    }
                }
            }
        }
    }
    Some(false)
}
