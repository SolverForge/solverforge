//! First improvement over repaired rows. Cuts are gaps in the original row;
//! prefix[k] excludes the arc crossing gap k, including the return at len.
use super::{Observe, RouteAccess, Row, Rows, Search, SIZE, WIDTH};

#[cfg(test)]
mod tests;

struct Path<'a> {
    owner: usize,
    depot: usize,
    nodes: &'a [usize],
    row: &'a mut Row,
    prefix: [i128; SIZE + 1],
    total: i128,
}

impl Path<'_> {
    fn left(&self, gap: usize) -> usize {
        if gap == 0 {
            self.depot
        } else {
            self.nodes[self.row[gap - 1] as usize]
        }
    }

    fn right(&self, gap: usize) -> usize {
        self.row
            .get(gap)
            .map_or(self.depot, |&x| self.nodes[x as usize])
    }

    fn edge(&self, gap: usize) -> i128 {
        let end = if gap == self.row.len() {
            self.total
        } else {
            self.prefix[gap + 1]
        };
        end - self.prefix[gap]
    }
}

impl<S, A: RouteAccess<S>, W: Observe> Search<'_, S, A, W> {
    pub(super) fn descend(&mut self, rows: &mut Rows) -> Option<u16> {
        let mut touched = 0;
        let mut dirty = [[true; WIDTH]; WIDTH];
        'restart: for _ in 0..16 {
            for a in 0..rows.len() {
                for b in a..rows.len() {
                    if !std::mem::take(&mut dirty[a][b]) {
                        continue;
                    }
                    if self.work.stopped() {
                        return None;
                    }
                    let improved = if a == b {
                        if rows[a].len() < 2 {
                            continue;
                        }
                        let mut p = self.path(a, &mut rows[a])?;
                        self.intra(&mut p)?
                    } else {
                        let (left, right) = rows.split_at_mut(b);
                        let mut s = self.path(a, &mut left[a])?;
                        let mut t = self.path(b, &mut right[0])?;
                        self.transfer(&mut s, &mut t)?
                            || self.transfer(&mut t, &mut s)?
                            || self.exchange(&mut s, &mut t)?
                            || self.tails(&mut s, &mut t)?
                    };
                    if improved {
                        for x in [a, b] {
                            touched |= 1 << x;
                            for y in 0..rows.len() {
                                dirty[x.min(y)][x.max(y)] = true;
                            }
                        }
                        continue 'restart;
                    }
                }
            }
            break;
        }
        Some(touched)
    }

    fn path<'r>(&mut self, owner: usize, row: &'r mut Row) -> Option<Path<'r>>
    where
        Self: 'r,
    {
        let mut path = Path {
            owner,
            depot: self.region.depots[owner],
            nodes: &self.region.nodes,
            row,
            prefix: [0; SIZE + 1],
            total: 0,
        };
        self.price(&mut path)?;
        Some(path)
    }

    fn price(&mut self, p: &mut Path<'_>) -> Option<()> {
        if !p.row.is_empty() {
            for i in 0..p.row.len() {
                if self.work.stopped() {
                    return None;
                }
                p.prefix[i + 1] = p.prefix[i] + self.arc(p.owner, p.left(i), p.right(i))?;
            }
            let n = p.row.len();
            p.total = p.prefix[n] + self.arc(p.owner, p.left(n), p.depot)?;
        }
        Some(())
    }

    fn removal(&mut self, p: &Path<'_>, i: usize) -> Option<i128> {
        let bridge = if p.row.len() == 1 {
            0
        } else {
            self.arc(p.owner, p.left(i), p.right(i + 1))?
        };
        Some(bridge - p.edge(i) - p.edge(i + 1))
    }

    fn cheaper_gap(&mut self, p: &Path<'_>, j: usize, node: usize, removal: i128) -> Option<bool> {
        let budget = p.edge(j) - removal;
        if budget <= 0 {
            return Some(false);
        }
        let first = self.arc(p.owner, p.left(j), node)?;
        Some(first < budget && self.arc(p.owner, node, p.right(j))? < budget - first)
    }

    fn intra(&mut self, p: &mut Path<'_>) -> Option<bool> {
        let a = p.owner;
        let n = p.row.len();
        for i in 0..n - 1 {
            let mut inside = 0;
            for j in i + 1..n {
                if self.work.stopped() {
                    return None;
                }
                inside += self.arc(a, p.right(j), p.left(j))? - p.edge(j);
                let budget = p.edge(i) + p.edge(j + 1) - inside;
                if budget <= 0 {
                    continue;
                }
                let first = self.arc(a, p.left(i), p.right(j))?;
                if first >= budget || self.arc(a, p.right(i), p.right(j + 1))? >= budget - first {
                    continue;
                }
                p.row[i..=j].reverse();
                let valid = self.valid(a, p.row);
                if valid == Some(true) {
                    return valid;
                }
                p.row[i..=j].reverse();
                valid?;
            }
        }
        for i in 0..n {
            let removal = self.removal(p, i)?;
            for j in 0..n {
                if self.work.stopped() {
                    return None;
                }
                let gap = j + usize::from(j > i);
                if i == j || !self.cheaper_gap(p, gap, p.right(i), removal)? {
                    continue;
                }
                let x = p.row.remove(i);
                p.row.insert(j, x);
                let valid = self.valid(a, p.row);
                if valid == Some(true) {
                    return valid;
                }
                p.row.remove(j);
                p.row.insert(i, x);
                valid?;
            }
        }
        Some(false)
    }

    fn transfer(&mut self, s: &mut Path<'_>, t: &mut Path<'_>) -> Option<bool> {
        for i in 0..s.row.len() {
            let removal = self.removal(s, i)?;
            let mut checked = false;
            for j in 0..=t.row.len() {
                if self.work.stopped() {
                    return None;
                }
                if !self.cheaper_gap(t, j, s.right(i), removal)? {
                    continue;
                }
                let x = s.row.remove(i);
                if !checked {
                    let valid = self.valid(s.owner, s.row);
                    if valid != Some(true) {
                        s.row.insert(i, x);
                        valid?;
                        break;
                    }
                    checked = true;
                }
                t.row.insert(j, x);
                let valid = self.valid(t.owner, t.row);
                if valid == Some(true) {
                    return valid;
                }
                t.row.remove(j);
                s.row.insert(i, x);
                valid?;
            }
        }
        Some(false)
    }

    fn exchange(&mut self, s: &mut Path<'_>, t: &mut Path<'_>) -> Option<bool> {
        for i in 0..s.row.len() {
            for j in 0..t.row.len() {
                if self.work.stopped() {
                    return None;
                }
                let mut budget = s.edge(i) + s.edge(i + 1) + t.edge(j) + t.edge(j + 1);
                let x = s.right(i);
                let y = t.right(j);
                budget -= self.arc(s.owner, s.left(i), y)?;
                if budget <= 0 {
                    continue;
                }
                budget -= self.arc(s.owner, y, s.right(i + 1))?;
                if budget <= 0 {
                    continue;
                }
                budget -= self.arc(t.owner, t.left(j), x)?;
                if budget <= 0 || self.arc(t.owner, x, t.right(j + 1))? >= budget {
                    continue;
                }
                std::mem::swap(&mut s.row[i], &mut t.row[j]);
                let valid = self.valid_pair(s, t);
                if valid == Some(true) {
                    return valid;
                }
                std::mem::swap(&mut s.row[i], &mut t.row[j]);
                valid?;
            }
        }
        Some(false)
    }

    fn valid_pair(&mut self, s: &Path<'_>, t: &Path<'_>) -> Option<bool> {
        Some(self.valid(s.owner, s.row)? && self.valid(t.owner, t.row)?)
    }

    // Price each suffix under its receiving owner, including its new return.
    fn suffixes(&mut self, from: &Path<'_>, to: &Path<'_>) -> Option<[i128; SIZE + 1]> {
        let mut cost = [0; SIZE + 1];
        let mut next = to.depot;
        for k in (0..from.row.len()).rev() {
            if self.work.stopped() {
                return None;
            }
            let node = from.right(k);
            cost[k] = self.arc(to.owner, node, next)? + cost[k + 1];
            next = node;
        }
        Some(cost)
    }

    fn join_cost(&mut self, s: &Path<'_>, i: usize, t: &Path<'_>, j: usize) -> Option<i128> {
        if j == t.row.len() {
            if i == 0 {
                return Some(0);
            }
            self.arc(s.owner, s.left(i), s.depot)
        } else {
            self.arc(s.owner, s.left(i), t.right(j))
        }
    }

    fn tails(&mut self, s: &mut Path<'_>, t: &mut Path<'_>) -> Option<bool> {
        let base = s.total + t.total;
        if base == 0 {
            return Some(false);
        }
        let to_t = self.suffixes(s, t)?;
        if self.oriented(s, t, base, &to_t)? {
            return Some(true);
        }
        if t.row.len() < 2 {
            return Some(false);
        }
        t.row.reverse();
        let result = self.price(t).and_then(|_| self.oriented(s, t, base, &to_t));
        if result != Some(true) {
            t.row.reverse();
        }
        result
    }

    fn oriented(
        &mut self,
        s: &mut Path<'_>,
        t: &mut Path<'_>,
        base: i128,
        to_t: &[i128],
    ) -> Option<bool> {
        let to_s = self.suffixes(t, s)?;
        for (i, &suffix) in to_t[..=s.row.len()].iter().enumerate() {
            let available = base - s.prefix[i] - suffix;
            if available <= 0 {
                continue;
            }
            for (j, &other) in to_s[..=t.row.len()].iter().enumerate() {
                if self.work.stopped() {
                    return None;
                }
                let budget = available - t.prefix[j] - other;
                if budget <= 0 {
                    continue;
                }
                let first = self.join_cost(s, i, t, j)?;
                if first >= budget || self.join_cost(t, j, s, i)? >= budget - first {
                    continue;
                }
                swap_tails(s.row, i, t.row, j);
                let valid = self.valid_pair(s, t);
                if valid == Some(true) {
                    return valid;
                }
                swap_tails(s.row, i, t.row, j);
                valid?;
            }
        }
        Some(false)
    }
}

fn swap_tails(s: &mut Row, i: usize, t: &mut Row, j: usize) {
    let common = (s.len() - i).min(t.len() - j);
    s[i..i + common].swap_with_slice(&mut t[j..j + common]);
    if i + common < s.len() {
        t.extend(s.drain(i + common..));
    } else {
        s.extend(t.drain(j + common..));
    }
}
