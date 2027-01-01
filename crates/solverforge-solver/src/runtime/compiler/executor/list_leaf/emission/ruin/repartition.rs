//! Search a bounded region using only declared route hooks. The trajectory
//! lives in source offsets; only the best complete permutation is a move.
use super::*;
use crate::builder::context::list_access::RouteAccess;
use crate::heuristic::r#move::list_kernel::Repartition;
use crate::stats::choice::Observe;
use rand::{rngs::SmallRng, seq::SliceRandom, RngExt, SeedableRng};

mod descent;
mod edits;
mod regret;
#[cfg(all(test, target_pointer_width = "64"))]
mod tests;

use edits::{Checkpoint, Trial};

const FANOUT: usize = 6;
const WIDTH: usize = FANOUT * 2;
const SIZE: usize = 64;
const ROUNDS: usize = 128;
type Row = SmallVec<[u8; SIZE]>;
type Rows = SmallVec<[Row; WIDTH]>;

struct Region {
    owners: SmallVec<[usize; WIDTH]>,
    depots: SmallVec<[usize; WIDTH]>,
    nodes: SmallVec<[usize; SIZE]>,
    ends: SmallVec<[u8; WIDTH]>,
}

pub(super) fn discover<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    routes: &[(usize, usize)],
    seed: u64,
    extended: bool,
    work: &mut impl Observe,
) -> Option<Repartition>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    if routes.len() < 2 || !slot.supports_repartition() {
        return None;
    }
    // Reserve a fraction of escape draws for a wider, longer search.
    let wide = extended || seed & 7 == 0;
    let width = if wide { WIDTH } else { FANOUT };
    let mut rng = SmallRng::seed_from_u64(seed);
    let (a, len) = routes[rng.random_range(0..routes.len())];
    if len >= SIZE {
        return None;
    }
    let pivot = (a, rng.random_range(0..len));
    let mut near = SmallVec::<[(f64, usize, usize); WIDTH]>::new();
    for &(b, n) in routes {
        if work.stopped() {
            return None;
        }
        if b == a || n > SIZE - len {
            continue;
        }
        let Some((distance, _)) =
            super::super::super::recreate_scope::neighbor(slot, solution, pivot, (b, 0), n, work)
        else {
            if work.stopped() {
                return None;
            }
            continue;
        };
        let i = near.partition_point(|p| p.0 <= distance);
        if i < width - 1 {
            if near.len() == width - 1 {
                near.pop();
            }
            near.insert(i, (distance, b, n));
        }
    }
    // A longer walk pays for a full second set of donors. If it cannot fit,
    // keep the ordinary neighborhood and its unchanged random stream.
    let wide = near.len() == WIDTH - 1 && near.iter().map(|p| p.2).sum::<usize>() <= SIZE - len;
    if extended && near.len() != WIDTH - 1 {
        return None;
    }
    let dense = !wide && near.len() == WIDTH - 1;
    if !wide {
        near.truncate(if extended {
            rng.random_range(2..=4)
        } else {
            FANOUT - 1
        });
    }
    near.push((0.0, a, len));
    if near.len() < 2 || near.iter().map(|p| p.2).sum::<usize>() > SIZE {
        return None;
    }
    near.sort_unstable_by_key(|p| p.1);
    let mut region = Region {
        owners: SmallVec::new(),
        depots: SmallVec::new(),
        nodes: SmallVec::new(),
        ends: SmallVec::new(),
    };
    let mut rows = Rows::new();
    for (_, owner, length) in near {
        if work.stopped() || ListAccess::list_len(slot, solution, owner) != length {
            return None;
        }
        let start = region.nodes.len();
        for pos in 0..length {
            if work.stopped() {
                return None;
            }
            if let Some(cost) = work.meter() {
                cost.index_rows += 1;
            }
            region.nodes.push(slot.route_node(solution, owner, pos)?);
        }
        if work.stopped() {
            return None;
        }
        if let Some(cost) = work.meter() {
            cost.probes += 1;
        }
        if !slot
            .route_feasible(solution, owner, &region.nodes[start..])
            .ok()?
        {
            return None;
        }
        if work.stopped() {
            return None;
        }
        if let Some(cost) = work.meter() {
            cost.probes += 1;
        }
        region.owners.push(owner);
        region.depots.push(slot.route_depot(solution, owner).ok()?);
        region.ends.push(region.nodes.len() as u8);
        rows.push((start as u8..region.nodes.len() as u8).collect());
    }
    let mut search = Search {
        slot,
        solution,
        region: &region,
        work,
        rng,
        route: [0; SIZE],
        distance: slot.static_route_distance(),
    };
    if extended && dense {
        search.rebuild(&mut rows)
    } else if extended {
        search.walk::<true>(&mut rows, true)
    } else {
        search.walk::<false>(&mut rows, wide).or_else(|| {
            if dense && region.owners.len() == FANOUT && !search.work.stopped() {
                region.restore(&mut rows, u16::MAX);
                search.rebuild(&mut rows)
            } else {
                None
            }
        })
    }?;
    region.plan(&rows)
}

impl Region {
    // Regret trials always start at the source permutation. Its inverse
    // needs just a bit for each touched row, including descent partners.
    fn restore(&self, rows: &mut Rows, touched: u16) {
        let mut start = 0;
        for (i, &end) in self.ends.iter().enumerate() {
            if touched & (1 << i) != 0 {
                rows[i].clear();
                rows[i].extend(start..end);
            }
            start = end;
        }
    }

    fn plan(&self, rows: &Rows) -> Option<Repartition> {
        let mut plan = Repartition {
            owners: SmallVec::new(),
            before: SmallVec::new(),
            after: SmallVec::new(),
            order: SmallVec::new(),
        };
        let mut offsets = [u8::MAX; SIZE];
        let mut changed = 0u16;
        let mut start = 0;
        let mut count = 0;
        for (i, row) in rows.iter().enumerate() {
            let end = self.ends[i];
            if !row.iter().copied().eq(start..end) {
                plan.owners.push(self.owners[i]);
                for src in start..end {
                    offsets[src as usize] = count;
                    count += 1;
                }
                plan.before.push(count);
                changed |= 1 << i;
            }
            start = end;
        }
        if plan.owners.len() < 2 {
            return None;
        }
        // Later owners can donate to earlier ones. Finalize the compact
        // source offsets first, then write each destination exactly once.
        while changed != 0 {
            let row = &rows[changed.trailing_zeros() as usize];
            changed &= changed - 1;
            plan.order
                .extend(row.iter().map(|&id| offsets[id as usize]));
            plan.after.push(plan.order.len() as u8);
        }
        Some(plan)
    }
}

struct Search<'a, S, A, W> {
    slot: &'a A,
    solution: &'a S,
    region: &'a Region,
    work: &'a mut W,
    rng: SmallRng,
    route: [usize; SIZE],
    distance: Option<fn(&S, usize, usize, usize) -> i64>,
}
impl<S, A: RouteAccess<S>, W: Observe> Search<'_, S, A, W> {
    fn arc(&mut self, i: usize, a: usize, b: usize) -> Option<i128> {
        let owner = self.region.owners[i];
        if let Some(cost) = self.work.meter() {
            cost.probes += 1;
        }
        let value = match self.distance {
            Some(distance) => distance(self.solution, owner, a, b),
            None => self.slot.route_distance(self.solution, owner, a, b).ok()?,
        };
        (0..i64::MAX).contains(&value).then_some(i128::from(value))
    }
    fn valid(&mut self, i: usize, row: &Row) -> Option<bool> {
        if self.work.stopped() {
            return None;
        }
        let ids = &mut self.route[..row.len()];
        for (node, &x) in ids.iter_mut().zip(row) {
            *node = self.region.nodes[x as usize];
        }
        self.valid_route(i, row.len())
    }
    fn valid_route(&mut self, i: usize, len: usize) -> Option<bool> {
        if let Some(cost) = self.work.meter() {
            cost.probes += 1;
        }
        self.slot
            .route_feasible(self.solution, self.region.owners[i], &self.route[..len])
            .ok()
    }
    fn length(&mut self, rows: &Rows) -> Option<i128> {
        let mut sum = 0;
        for (i, row) in rows.iter().enumerate() {
            if row.is_empty() {
                continue;
            }
            let depot = self.region.depots[i];
            let mut prev = depot;
            for &id in row {
                let node = self.region.nodes[id as usize];
                sum += self.arc(i, prev, node)?;
                prev = node;
            }
            sum += self.arc(i, prev, depot)?;
        }
        Some(sum)
    }
    fn insert(
        &mut self,
        rows: &mut Rows,
        active: &[usize],
        id: u8,
        trial: &mut Trial,
        checkpoint: &mut Checkpoint,
    ) -> Option<bool> {
        let node = self.region.nodes[id as usize];
        let mut gaps = SmallVec::<[(i128, u8, u8); 128]>::new();
        for &i in active {
            if self.work.stopped() {
                return None;
            }
            let depot = self.region.depots[i];
            let mut prev = depot;
            let row = &rows[i];
            for pos in 0..=row.len() {
                let next = row
                    .get(pos)
                    .map_or(depot, |&k| self.region.nodes[k as usize]);
                let old = if row.is_empty() {
                    0
                } else {
                    self.arc(i, prev, next)?
                };
                let delta = self.arc(i, prev, node)? + self.arc(i, node, next)? - old;
                if !self.rng.random_ratio(1, 100) {
                    gaps.push((delta, i as u8, pos as u8));
                }
                prev = next;
            }
        }
        // Try the minimum first. Only order the remaining gaps on rejection.
        if gaps.is_empty() {
            return Some(false);
        }
        gaps.select_nth_unstable(0);
        for index in 0..gaps.len() {
            if index == 1 {
                gaps[1..].sort_unstable();
            }
            let (_, i, pos) = gaps[index];
            let row = &mut rows[i as usize];
            row.insert(pos as usize, id);
            if self.valid(i as usize, row)? {
                trial.inserted(checkpoint, i, pos, row);
                return Some(true);
            }
            row.remove(pos as usize);
        }
        Some(false)
    }
    fn walk<const RETIRE: bool>(&mut self, rows: &mut Rows, wide: bool) -> Option<()> {
        let rounds = if wide { ROUNDS * 8 } else { ROUNDS };
        let mut cost = self.length(rows)?;
        let mut best = cost;
        let mut checkpoint = Checkpoint::new();
        let original = cost;
        let scale = cost as f64 / (self.region.nodes.len() + rows.len()) as f64;
        let mut active: SmallVec<[usize; WIDTH]> = (0..rows.len()).collect();
        'next: for round in 0..rounds {
            if self.work.stopped() {
                return None;
            }
            active.shuffle(&mut self.rng);
            let chosen = &active[..self.rng.random_range(2..=rows.len().min(FANOUT))];
            let anchor = if wide {
                let Some(row) = chosen.iter().map(|&i| &rows[i]).find(|r| !r.is_empty()) else {
                    continue;
                };
                Some(self.region.nodes[row[self.rng.random_range(0..row.len())] as usize])
            } else {
                None
            };
            let mut trial = Trial::default();
            // During sustained escape, occasionally redistribute a complete
            // route without letting greedy insertion immediately recreate it.
            let retire = RETIRE && round % 8 == 0 && !rows[chosen[0]].is_empty();
            let destinations = if retire {
                let i = chosen[0];
                let size = rows[i].len();
                trial.cut(&mut checkpoint, i, &mut rows[i], 0, size);
                &chosen[1..]
            } else {
                chosen
            };
            for &i in destinations {
                let row = &mut rows[i];
                if row.is_empty() {
                    continue;
                }
                let size = self.rng.random_range(1..=row.len().min(5));
                let start = if let Some(pivot) = anchor {
                    let mut closest = (i128::MAX, 0);
                    for (pos, &offset) in row.iter().enumerate() {
                        closest = closest
                            .min((self.arc(i, pivot, self.region.nodes[offset as usize])?, pos));
                    }
                    let pos = closest.1;
                    self.rng
                        .random_range((pos + 1).saturating_sub(size)..=pos.min(row.len() - size))
                } else {
                    self.rng.random_range(0..=row.len() - size)
                };
                trial.cut(&mut checkpoint, i, row, start, size);
            }
            let mut order: Row = (0..trial.removed.len() as u8).collect();
            order.shuffle(&mut self.rng);
            for &index in &order {
                let id = trial.removed[index as usize];
                if !self.insert(rows, destinations, id, &mut trial, &mut checkpoint)? {
                    trial.rollback(rows);
                    continue 'next;
                }
            }
            for &i in chosen {
                if !self.valid(i, &rows[i])? {
                    trial.rollback(rows);
                    continue 'next;
                }
            }
            let new = self.length(rows)?;
            let temperature = scale * 0.25 * 0.01_f64.powf(round as f64 / rounds as f64);
            if new <= cost
                || (temperature > 0.0
                    && self.rng.random::<f64>() < ((cost - new) as f64 / temperature).exp())
            {
                cost = new;
                if cost < best {
                    best = cost;
                    checkpoint = Checkpoint::new();
                }
            } else {
                trial.rollback(rows);
            }
        }
        if best == original {
            return None;
        }
        checkpoint.restore(rows);
        Some(())
    }
}
