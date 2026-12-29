//! Exact fixed-point debt for up to 65,535 enabled lanes of weight u64::MAX.
use super::{Turn, TURN};

// A live total fits in 80 bits. Its Q32 cap fits in 112, but a product of
// two totals may need 160. Clip before projecting, as centering would after.
pub(super) fn project(debt: i128, old: u128, new: u128) -> i128 {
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

pub(super) fn center(turns: &mut [Turn], order: &[usize], cap: i128) {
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
            .filter(|t| t.weight != 0 && t.debt * direction > -cap)
            .count() as u128;
        let share = (remaining / available).max(1);
        for &j in order {
            let t = &mut turns[j];
            if t.weight == 0 {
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
            weight: u64::MAX
        };
        65535
    ];
    center(&mut turns, &(0..65535).collect::<Vec<_>>(), cap);
    assert!(turns.iter().all(|t| t.debt == 0));
}
