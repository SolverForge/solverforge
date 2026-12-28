//! Insertion opportunity cost, shared by construction and joint repair.
use solverforge_core::score::Score;
use std::cmp::Ordering;

/// Keep the two scores, not their difference: even a valid pair can span
/// more than an i64. A missing runner-up makes the placement urgent.
#[derive(Copy, Clone, Debug)]
pub(crate) struct RegretValue<Sc> {
    best: Sc,
    second: Option<Sc>,
}
impl<Sc: Score> RegretValue<Sc> {
    pub(crate) fn new(best: Sc, second: Option<Sc>) -> Self {
        Self { best, second }
    }
    pub(crate) fn compare(self, other: Self) -> Ordering {
        match (self.second, other.second) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(left), Some(right)) if left == right => self.best.cmp(&other.best),
            (Some(left), Some(right)) => {
                for level in 0..Sc::levels_count() {
                    let gap = |a: Sc, b: Sc| {
                        i128::from(a.level_number(level)) - i128::from(b.level_number(level))
                    };
                    let order = gap(self.best, left).cmp(&gap(other.best, right));
                    if !order.is_eq() {
                        return order;
                    }
                }
                Ordering::Equal
            }
        }
    }
}
