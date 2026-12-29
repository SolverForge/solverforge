//! Compare strict improvement with full tours, isolating one legal alternative
//! at a time so an earlier gain cannot hide a missed or mispriced move.
use super::super::{Region, Rows, Search, SIZE};
use crate::{DefaultCrossEntityDistanceMeter as Meter, ListVariableSlot};
use rand::{rngs::SmallRng, SeedableRng};

const OWNERS: [usize; 2] = [3, 7];
const DEPOTS: [usize; 2] = [11, 13];
const NODES: [usize; 4] = [8, 2, 6, 1];
type Tours = [Vec<usize>; 2];
type ArcKey = (usize, usize, usize);

fn index(owner: usize) -> usize {
    OWNERS.iter().position(|&id| id == owner).unwrap()
}

struct Case<'a> {
    start: &'a Tours,
    target: &'a Tours,
    blocked: Option<usize>,
    surcharge: Option<(ArcKey, i64)>,
}

impl Case<'_> {
    fn feasible(&self, owner: usize, route: &[usize]) -> bool {
        let i = index(owner);
        route == self.start[i] || (self.blocked != Some(i) && route == self.target[i])
    }

    fn cost(&self, owner: usize, from: usize, to: usize) -> i64 {
        assert_ne!(from, to, "empty tours have no depot loop");
        let base = (owner * from * 17 + to * 23 + from * to * owner) % 41;
        let extra = self.surcharge.filter(|&(key, _)| key == (owner, from, to));
        (base as i64) * 1_000_000_000 + extra.map_or(0, |(_, fee)| fee)
    }

    fn total(&self, arcs: &[ArcKey]) -> i128 {
        arcs.iter()
            .map(|&(o, a, b)| i128::from(self.cost(o, a, b)))
            .sum()
    }
}

fn arcs(tours: &Tours) -> Vec<ArcKey> {
    let mut result = Vec::new();
    for (i, route) in tours.iter().enumerate() {
        if !route.is_empty() {
            let cycle = [&[DEPOTS[i]], route.as_slice(), &[DEPOTS[i]]].concat();
            result.extend(cycle.windows(2).map(|w| (OWNERS[i], w[0], w[1])));
        }
    }
    result
}

fn slot<'a>() -> ListVariableSlot<Case<'a>, usize, Meter, Meter> {
    ListVariableSlot::new(
        "Owner",
        |_| 4,
        |_| unreachable!(),
        |_, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, i| NODES[i],
        |_, &id| id,
        |_| 8,
        Meter,
        Meter,
        "visits",
        0,
        None,
        Some(|_, _, _| unreachable!()),
        Some(|_, owner| DEPOTS[index(owner)]),
        Some(Case::cost),
        Some(Case::feasible),
        None,
        None,
        None,
        None,
    )
}

// A permutation of four visits and one separator covers every ordered pair
// of routes, including both placements of an empty route.
fn partitions(ids: &mut [usize; 5], pos: usize, out: &mut Vec<Tours>) {
    if pos == ids.len() {
        let gap = ids.iter().position(|&x| x == 0).unwrap();
        out.push([ids[..gap].to_vec(), ids[gap + 1..].to_vec()]);
        return;
    }
    for i in pos..ids.len() {
        ids.swap(i, pos);
        partitions(ids, pos + 1, out);
        ids.swap(i, pos);
    }
}

// Recognize neighbours from the two complete assignments, without using
// production cut coordinates, pricing, mutation or traversal order.
fn neighbours(start: &Tours, end: &Tours) -> bool {
    if start == end {
        return false;
    }
    // Removing a relocated node from both assignments makes them identical.
    if NODES.iter().any(|id| {
        start.iter().zip(end).all(|(a, b)| {
            a.iter()
                .filter(|x| *x != id)
                .eq(b.iter().filter(|x| *x != id))
        })
    }) {
        return true;
    }
    if start[0].len() == end[0].len() {
        let differences = [0, 1].map(|i| {
            (0..start[i].len())
                .filter(|&j| start[i][j] != end[i][j])
                .collect::<Vec<_>>()
        });
        if differences.iter().all(|d| d.len() == 1) {
            return true; // one exchange across owners
        }
        for i in 0..2 {
            if differences[1 - i].is_empty() {
                let d = &differences[i];
                let span = d[0]..=*d.last().unwrap();
                return start[i][span.clone()].iter().rev().eq(&end[i][span]);
            }
        }
    }
    // The two new prefixes retain their owners; the remaining suffixes
    // must match the opposite routes, possibly with owner two reversed.
    let reversed: Vec<_> = start[1].iter().rev().copied().collect();
    [&start[1], &reversed].iter().any(|right| {
        (0..=start[0].len().min(end[0].len())).any(|keep| {
            let Some(other) = right.len().checked_sub(end[0].len() - keep) else {
                return false;
            };
            end[0].starts_with(&start[0][..keep])
                && end[0].ends_with(&right[other..])
                && end[1].starts_with(&right[..other])
                && end[1].ends_with(&start[0][keep..])
        })
    })
}

#[test]
fn directed_descent_matches_full_tours_and_each_owner_veto() {
    let mut all = Vec::new();
    partitions(&mut [8, 2, 6, 1, 0], 0, &mut all);
    assert_eq!(all.len(), 120);
    let region = Region {
        owners: OWNERS.into_iter().collect(),
        depots: DEPOTS.into_iter().collect(),
        nodes: NODES.into_iter().collect(),
        ends: [2, 4].into_iter().collect(),
    };
    for start in &all {
        let before = arcs(start);
        let mut alternatives = 0;
        for target in all.iter().filter(|t| neighbours(start, t)) {
            alternatives += 1;
            let after = arcs(target);
            let mut case = Case {
                start,
                target,
                blocked: None,
                surcharge: None,
            };
            // Shift one exclusive edge on each tour to straddle the strict
            // threshold by one, including equal-cost alternatives.
            let old = *before.iter().find(|e| !after.contains(e)).unwrap();
            let new = *after.iter().find(|e| !before.contains(e)).unwrap();
            let delta = case.total(&after) - case.total(&before);
            for want in [-1, 0, 1] {
                let shift = want - delta;
                case.surcharge = Some((if shift < 0 { old } else { new }, shift.abs() as i64));
                assert_eq!(case.total(&after) - case.total(&before), want);
                for blocked in [None, Some(0), Some(1)] {
                    if blocked.is_some_and(|i| want >= 0 || start[i] == target[i]) {
                        continue;
                    }
                    case.blocked = blocked;
                    let mut rows: Rows = start
                        .iter()
                        .map(|row| {
                            row.iter()
                                .map(|id| NODES.iter().position(|n| n == id).unwrap() as u8)
                                .collect()
                        })
                        .collect();
                    let mut search = Search {
                        slot: &slot(),
                        solution: &case,
                        region: &region,
                        work: &mut (),
                        rng: SmallRng::seed_from_u64(0),
                        route: [0; SIZE],
                        distance: Some(Case::cost),
                    };
                    search.descend(&mut rows).unwrap();
                    let expected = if want < 0 && blocked.is_none() {
                        target
                    } else {
                        start
                    };
                    assert_eq!(rows.len(), expected.len());
                    for (row, tour) in rows.iter().zip(expected) {
                        assert!(
                            row.iter()
                                .map(|&id| NODES[id as usize])
                                .eq(tour.iter().copied()),
                            "{start:?} -> {target:?}, delta={want}, veto={blocked:?}, got {rows:?}"
                        );
                    }
                }
            }
        }
        assert!(
            alternatives >= NODES.len(),
            "missing transfers for {start:?}"
        );
    }
}
