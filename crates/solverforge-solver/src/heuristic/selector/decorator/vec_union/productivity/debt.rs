//! Exact fixed-point debt for up to 65,535 enabled lanes of weight u64::MAX.
use super::{Shares, Traversal, Turn, TURN};

impl Turn {
    fn projected_debt(&self, live: bool, old: u128, new: u128) -> i128 {
        if self.live && live && old != 0 {
            project(self.debt, old, new)
        } else {
            0
        }
    }
}

impl Traversal {
    pub(super) fn rebase(&mut self, weights: Shares<'_>, order: &[usize], restore: bool) {
        self.needs_restart = !restore;
        let old = self.total;
        self.total = if restore {
            weights.total()
        } else {
            self.turns
                .iter()
                .zip(weights.iter())
                .filter(|(t, _)| t.live)
                .map(|(_, w)| u128::from(w))
                .sum()
        };
        for (i, t) in self.turns.iter_mut().enumerate() {
            let live = if restore {
                weights.weight(i) != 0
            } else {
                t.live
            };
            t.debt = t.projected_debt(live, old, self.total);
            t.live = live;
        }
        self.center(order);
    }

    pub(super) fn restart(&mut self, weights: Shares<'_>, order: &[usize]) {
        if self.needs_restart {
            self.rebase(weights, order, true);
        }
    }

    pub(super) fn center(&mut self, order: &[usize]) {
        center(&mut self.turns, order, self.total as i128 * TURN);
    }

    // Transfer the old traversal to the trace. Write only the projected
    // schedule into its recycled buffer, before either side restores lanes.
    pub(super) fn fork(&mut self, frozen: &mut Self, weights: Shares<'_>, order: &[usize]) {
        std::mem::swap(self, frozen);
        let total = weights.total();
        self.total = total;
        self.needs_restart = false;
        self.turns.extend(
            frozen
                .turns
                .iter()
                .zip(weights.iter())
                .map(|(turn, weight)| Turn {
                    debt: turn.projected_debt(weight != 0, frozen.total, total),
                    age: turn.age,
                    live: weight != 0,
                }),
        );
        self.center(order);
    }
}

// A live total fits in 80 bits. Its Q32 cap fits in 112, but a product of
// two totals may need 160. Clip before projecting, as centering would after.
fn project(debt: i128, old: u128, new: u128) -> i128 {
    let size = debt.unsigned_abs().min(old * TURN as u128);
    let remainder = size % old;
    let fraction = match remainder.checked_mul(new) {
        Some(product) => product / old,
        None => wide_fraction(remainder, new, old),
    };
    debt.signum() * ((size / old) * new + fraction) as i128
}

// Long division of a*b/d, maintaining the quotient and remainder for each
// leading prefix of b. Since a < d, each step adds at most two quotient units.
#[cold]
fn wide_fraction(a: u128, b: u128, d: u128) -> u128 {
    let (mut q, mut r) = (0, 0);
    for bit in (0..u128::BITS - b.leading_zeros()).rev() {
        q *= 2;
        r *= 2;
        if b & (1 << bit) != 0 {
            r += a;
        }
        while r >= d {
            r -= d;
            q += 1;
        }
    }
    q
}

fn center(turns: &mut [Turn], order: &[usize], cap: i128) {
    // Each unsigned subtotal fits in 128 bits, their signed difference may not.
    let (mut positive, mut negative) = (0u128, 0u128);
    for t in turns.iter_mut() {
        t.debt = t.debt.clamp(-cap, cap);
        if t.debt < 0 {
            negative += t.debt.unsigned_abs();
        } else {
            positive += t.debt as u128;
        }
    }
    let direction = if positive > negative { 1 } else { -1 };
    let mut remaining = positive.abs_diff(negative);
    while remaining != 0 {
        let available = turns
            .iter()
            .filter(|t| t.live && t.debt * direction > -cap)
            .count() as u128;
        let share = (remaining / available).max(1);
        for &j in order {
            let t = &mut turns[j];
            if !t.live {
                continue;
            }
            let delta = remaining.min(share).min((cap + direction * t.debt) as u128);
            t.debt -= direction * delta as i128;
            remaining -= delta;
            if remaining == 0 {
                break;
            }
        }
    }
}

#[test]
fn wide_debt_projects_exactly_and_centers_at_maximum_width() {
    let total = u128::from(u64::MAX) * 65535;
    let cap = total as i128 * TURN;
    assert_eq!(project(cap - 1, total, total - 1), cap - TURN - 1);
    assert_eq!(project(1 - cap, total, total + 1), 2 - cap - TURN);
    let mut turns = vec![
        Turn {
            debt: cap,
            age: 0,
            live: true
        };
        65535
    ];
    center(&mut turns, &(0..65535).collect::<Vec<_>>(), cap);
    assert!(turns.iter().all(|t| t.debt == 0));
}
