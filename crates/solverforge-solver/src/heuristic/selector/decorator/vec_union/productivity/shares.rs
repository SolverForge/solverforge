//! One schedule per policy. Both traversals read it; only their live sets,
//! ages and debts diverge when a speculative window runs ahead.
use super::super::UnionWeights;
use super::TURN;

pub(super) enum Base {
    Equal(usize),
    Owned(Vec<u64>),
    // The policy outlives the cursor. Compile its active (possibly promoted)
    // intervals to the Q32 increments used directly by the debt loop.
    Increments(Vec<i128>),
}

impl Base {
    pub(super) fn new(weights: UnionWeights<'_>) -> Self {
        match weights {
            UnionWeights::Equal(n) => Self::Equal(n),
            UnionWeights::Owned(values) => Self::Owned(values),
            _ => Self::Increments(weights.iter().map(|w| i128::from(w) * TURN).collect()),
        }
    }
    pub(super) fn current<'a>(&'a self, adjusted: &'a [u64]) -> Shares<'a> {
        if !adjusted.is_empty() {
            return Shares::Weights(adjusted);
        }
        match self {
            Self::Equal(n) => Shares::Equal(*n),
            Self::Owned(values) => Shares::Weights(values),
            Self::Increments(steps) => Shares::Increments(steps),
        }
    }
    #[cfg(test)]
    pub(super) fn owned(&self) -> &[u64] {
        let Self::Owned(values) = self else {
            panic!("expected transferred union weights")
        };
        values
    }
}

#[derive(Clone, Copy)]
pub(super) enum Shares<'a> {
    Equal(usize),
    Weights(&'a [u64]),
    Increments(&'a [i128]),
}
impl<'a> Shares<'a> {
    pub(super) fn len(self) -> usize {
        match self {
            Self::Equal(n) => n,
            Self::Weights(w) => w.len(),
            Self::Increments(d) => d.len(),
        }
    }
    pub(super) fn increment(self, i: usize) -> i128 {
        match self {
            Self::Equal(_) => TURN,
            Self::Weights(w) => i128::from(w[i]) * TURN,
            Self::Increments(d) => d[i],
        }
    }
    pub(super) fn weight(self, i: usize) -> u64 {
        match self {
            Self::Equal(_) => 1,
            Self::Weights(w) => w[i],
            Self::Increments(d) => (d[i] / TURN) as u64,
        }
    }
    pub(super) fn iter(self) -> impl ExactSizeIterator<Item = u64> + 'a {
        (0..self.len()).map(move |i| self.weight(i))
    }
    pub(super) fn total(self) -> u128 {
        self.iter().map(u128::from).sum()
    }
}
impl super::Productivity {
    pub(crate) fn shares(&self) -> impl Iterator<Item = u64> + '_ {
        self.schedule.current().iter()
    }
    #[cfg(test)]
    pub(crate) fn weights(&self) -> Vec<u64> {
        self.shares().collect()
    }
    #[cfg(test)]
    pub(crate) fn owned_base(&self) -> &[u64] {
        self.schedule.base.owned()
    }
}

pub(super) struct Schedule {
    pub(super) base: Base,
    pub(super) adjusted: Vec<u64>,
    previous: Vec<u64>,
    pending: bool,
}
impl Schedule {
    pub(super) fn new(base: Base) -> Self {
        Self {
            base,
            adjusted: Vec::new(),
            previous: Vec::new(),
            pending: false,
        }
    }
    pub(super) fn current(&self) -> Shares<'_> {
        self.base.current(&self.adjusted)
    }
    pub(super) fn previous(&self) -> Shares<'_> {
        self.base.current(&self.previous)
    }
    pub(super) fn active(&self) -> Shares<'_> {
        if self.pending {
            self.previous()
        } else {
            self.current()
        }
    }
    pub(super) fn changed(&self) -> bool {
        !self.previous().iter().eq(self.current().iter())
    }
    pub(super) fn restart(&mut self) -> bool {
        std::mem::take(&mut self.pending) && self.changed()
    }
    // A settled window affects the next restart, never an in-flight turn.
    // The old schedule then serves as the frozen trace until the next update.
    pub(super) fn stage(&mut self) {
        if !self.pending {
            std::mem::swap(&mut self.previous, &mut self.adjusted);
            self.pending = true;
        }
    }
}
