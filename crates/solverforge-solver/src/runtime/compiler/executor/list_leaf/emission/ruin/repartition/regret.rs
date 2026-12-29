//! Restore a dense region by prioritizing nodes with few good alternative owners.
use super::*;

impl<S, A: RouteAccess<S>, W: Observe> Search<'_, S, A, W> {
    pub(super) fn rebuild(&mut self) -> Option<Rows> {
        let mut base = Rows::new();
        let mut start = 0;
        for &end in &self.region.ends {
            base.push((start..end).collect());
            start = end;
        }
        let original = self.length(&base)?;
        let mut active: [usize; FANOUT] = std::array::from_fn(|i| i);
        let active = &mut active[..base.len()];
        let mut gaps = [[None; FANOUT]; SIZE];
        'trial: for _ in 0..ROUNDS {
            if self.work.stopped() {
                return None;
            }
            active.shuffle(&mut self.rng);
            let chosen = if active.len() == FANOUT {
                &active[..self.rng.random_range(3..=5)]
            } else {
                &active[..]
            };
            let mut rows: Rows = base.iter().map(|r| Row::from_slice(r)).collect();
            let mut pool = Row::new();
            let mode = self.rng.random_range(0..4);
            let width = self.rng.random_range(2..=6);
            for &i in chosen {
                let row = &mut rows[i];
                let size = self.rng.random_range(1..=width).min(row.len());
                if mode == 0 {
                    for _ in 0..size {
                        pool.push(row.remove(self.rng.random_range(0..row.len())));
                    }
                } else if mode == 1 && pool.is_empty() {
                    pool.extend(row.drain(..));
                } else {
                    let start = self.rng.random_range(0..=row.len() - size);
                    pool.extend(row.drain(start..start + size));
                }
            }
            pool.shuffle(&mut self.rng);
            // The first pass overwrites every active entry. After insertion
            // only the receiving route has different legal positions or costs.
            let mut dirty = None;
            while !pool.is_empty() {
                let mut choice = None;
                for (idx, &id) in pool.iter().enumerate() {
                    let mut first = (i128::MAX, 0, 0);
                    let mut second = i128::MAX;
                    for &i in chosen {
                        let gap = &mut gaps[id as usize][i];
                        if dirty.is_none_or(|owner| owner == i) {
                            *gap = self.cheapest_gap(i, &rows[i], id)?;
                        }
                        if let Some((cost, pos)) = *gap {
                            if cost < first.0 {
                                second = first.0;
                                first = (cost, i, pos);
                            } else {
                                second = second.min(cost);
                            }
                        }
                    }
                    if first.0 == i128::MAX {
                        continue 'trial;
                    }
                    let regret = second.saturating_sub(first.0);
                    choice = choice.max(Some((second == i128::MAX, regret, idx, first.1, first.2)));
                }
                let (_, _, idx, i, pos) = choice?;
                rows[i].insert(pos, pool.swap_remove(idx));
                dirty = Some(i);
            }
            for &i in chosen {
                if !self.valid(i, &rows[i])? {
                    continue 'trial;
                }
            }
            self.descend(&mut rows)?;
            if self.length(&rows)? < original {
                return Some(rows);
            }
        }
        None
    }

    fn cheapest_gap(&mut self, i: usize, row: &Row, id: u8) -> Option<Option<(i128, usize)>> {
        if self.work.stopped() {
            return None;
        }
        let node = self.region.nodes[id as usize];
        let depot = self.region.depots[i];
        let mut prev = depot;
        let mut best = None;
        // Slide one hole through the borrowed route's node IDs. Even a
        // skipped gap advances the prefix; the suffix stays in place.
        for (dst, &x) in self.route[1..=row.len()].iter_mut().zip(row) {
            *dst = self.region.nodes[x as usize];
        }
        for pos in 0..=row.len() {
            let next = if pos == row.len() {
                depot
            } else {
                self.route[pos + 1]
            };
            let old = if row.is_empty() {
                0
            } else {
                self.arc(i, prev, next)?
            };
            let cost = self.arc(i, prev, node)? + self.arc(i, node, next)? - old;
            if best.is_none_or(|(c, _)| cost < c) {
                if self.work.stopped() {
                    return None;
                }
                self.route[pos] = node;
                if self.valid_route(i, row.len() + 1)? {
                    best = Some((cost, pos));
                }
            }
            self.route[pos] = next;
            prev = next;
        }
        Some(best)
    }
}
