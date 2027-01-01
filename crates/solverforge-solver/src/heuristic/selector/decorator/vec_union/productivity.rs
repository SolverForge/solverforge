//! Per-occurrence direct credit. Only consumed turns survive the step.
const ONE: u128 = 1 << 16;
mod debt;
#[cfg(test)]
#[path = "tests/ownership.rs"]
mod ownership;
const TURN: i128 = 1 << 32;
const LIMIT: u128 = 1 << 47;

#[derive(Default)]
struct Lane {
    gain: u128,
    work: u128,
    reward: u128,
    priority: Option<usize>,
    cost: u128,
    raw: u128,
}

#[derive(Clone, Copy, Default)]
struct Turn {
    debt: i128,
    age: u64,
    live: bool,
}

#[derive(Default)]
struct Traversal {
    turns: Vec<Turn>,
    total: u128,
    needs_restart: bool,
}

impl Traversal {
    fn new(weights: Shares<'_>) -> Self {
        Self {
            turns: weights
                .iter()
                .map(|weight| Turn {
                    live: weight != 0,
                    ..Turn::default()
                })
                .collect(),
            total: weights.total(),
            needs_restart: false,
        }
    }

    fn rebase(&mut self, weights: Shares<'_>, order: &[usize], restore: bool) {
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
            let returning = !t.live;
            if restore {
                t.live = weights.weight(i) != 0;
            }
            t.debt = if returning || !t.live || old == 0 {
                0
            } else {
                debt::project(t.debt, old, self.total)
            };
        }
        self.center(order);
    }

    fn restart(&mut self, weights: Shares<'_>, order: &[usize]) {
        if self.needs_restart {
            self.rebase(weights, order, true);
        }
    }

    fn center(&mut self, order: &[usize]) {
        debt::center(&mut self.turns, order, self.total as i128 * TURN);
    }

    #[inline]
    fn next(
        &mut self,
        order: &[usize],
        weights: Shares<'_>,
        origin: Option<&Self>,
    ) -> Option<usize> {
        let overdue = 4 * order.len() as u64;
        if self.total == 0 {
            return None;
        }
        let mut best = None;
        let mut key = (0, i128::MIN);
        for &i in order {
            let t = &mut self.turns[i];
            let prior = origin.map_or(&*t, |source| &source.turns[i]);
            if !prior.live {
                continue;
            }
            let age = prior.age;
            t.debt = prior.debt + weights.increment(i);
            t.live = true;
            let score = if age >= overdue {
                (age, 0)
            } else {
                (0, t.debt)
            };
            if score > key {
                best = Some(i);
                key = score;
            }
            t.age = age + 1;
        }
        let i = best?;
        self.turns[i].age = 0;
        self.turns[i].debt -= self.total as i128 * TURN;
        if key.0 != 0 {
            self.center(order);
        }
        Some(i)
    }
}

// Trace only. Replay the same consumed prefix with the preceding window's
// weights. Stop at the first divergence: later outcomes are unknowable.
#[derive(Default)]
struct Comparison {
    frozen: Traversal,
    updated_after: u64,
    attempts: u64,
    active: bool,
    complete: bool,
    event: Option<(usize, crate::SearchChoiceRedirect)>,
}

mod shares;
use shares::{Base, Schedule, Shares};

pub(crate) struct Productivity {
    comparison: Option<Box<Comparison>>,
    schedule: Schedule,
    order: Vec<usize>,
    lanes: Vec<Lane>,
    active_level: Option<usize>,
    dormant: Vec<(Option<usize>, Vec<u128>)>,
    attempts: u128,
    committed: Traversal,
    tentative: Traversal,
    first_reservation: bool,
    pub(crate) shifts: u64,
    pub(crate) failures: u64,
    damaged: bool,
}

impl Productivity {
    pub(crate) fn equal(count: usize, offset: usize) -> Self {
        Self::from_schedule(super::UnionWeights::Equal(count), offset, 1)
    }
    #[cfg(test)]
    pub(crate) fn new(base: Vec<u64>, offset: usize, stride: usize) -> Self {
        Self::from_schedule(super::UnionWeights::Owned(base), offset, stride)
    }
    pub(super) fn from_schedule(
        weights: super::UnionWeights<'_>,
        offset: usize,
        stride: usize,
    ) -> Self {
        let base = Base::new(weights);
        let initial = base.current(&[]);
        let enabled = initial.iter().filter(|&w| w != 0).count();
        assert!((2..=65535).contains(&enabled));
        // Filter after seeding: renumbering children would change tie order.
        // Exhaustion is temporary, but a zero base weight never becomes live.
        let mut order = Vec::with_capacity(enabled);
        let mut lane = offset;
        for _ in 0..initial.len() {
            if initial.weight(lane) != 0 {
                order.push(lane);
            }
            lane += stride;
            if lane >= initial.len() {
                lane -= initial.len();
            }
        }
        debug_assert_eq!(order.len(), enabled);
        Self {
            comparison: None,
            active_level: None,
            dormant: Vec::new(),
            order,
            lanes: initial.iter().map(|_| Lane::default()).collect(),
            attempts: 0,
            committed: Traversal::new(initial),
            tentative: Traversal {
                turns: vec![Turn::default(); initial.len()],
                total: initial.total(),
                needs_restart: false,
            },
            first_reservation: true,
            schedule: Schedule::new(base),
            shifts: 0,
            failures: 0,
            damaged: false,
        }
    }
    #[cfg(test)]
    pub(crate) fn turn_order(&self) -> &[usize] {
        &self.order
    }
    pub(crate) fn reserve(&mut self) -> Option<usize> {
        // The first draw writes the advanced state directly. Disabled lanes
        // never enter the order; restart restores every enabled lane.
        let origin = std::mem::take(&mut self.first_reservation).then_some(&self.committed);
        self.tentative
            .next(&self.order, self.schedule.active(), origin)
    }
    pub(crate) fn exhausted(&mut self, i: usize) {
        self.tentative.turns[i].live = false;
        self.tentative
            .rebase(self.schedule.active(), &self.order, false);
    }
    pub(crate) fn consume(&mut self, i: usize, yielded: bool) {
        assert_eq!(self.next_consumed(), i);
        if !yielded {
            self.drop_consumed(i);
        }
    }
    pub(crate) fn next_consumed(&mut self) -> usize {
        let actual = self
            .committed
            .next(&self.order, self.schedule.active(), None)
            .expect("a consumed turn must be live");
        if let Some(c) = &mut self.comparison {
            c.attempts += 1;
            if c.active {
                let other = c
                    .frozen
                    .next(&self.order, self.schedule.previous(), None)
                    .expect("matching prefixes have identical live lanes");
                if actual != other {
                    let weights = self.schedule.active();
                    let before = self.schedule.previous();
                    c.event = Some((
                        actual,
                        crate::SearchChoiceRedirect {
                            updated_after: c.updated_after,
                            attempt: c.attempts,
                            previous_lane: other,
                            before: (before.weight(actual), before.total()),
                            after: (weights.weight(actual), weights.total()),
                        },
                    ));
                    c.active = false;
                    c.complete = true;
                }
            }
        }
        actual
    }
    pub(crate) fn drop_consumed(&mut self, i: usize) {
        if let Some(c) = self.comparison.as_mut().filter(|c| c.active) {
            c.frozen.turns[i].live = false;
            c.frozen
                .rebase(self.schedule.previous(), &self.order, false);
        }
        self.committed.turns[i].live = false;
        self.committed
            .rebase(self.schedule.active(), &self.order, false);
    }
    pub(crate) fn restart(&mut self) {
        #[cfg(test)]
        crate::stats::choice::TURN_TRACE.with_borrow_mut(|trace| {
            if let Some(t) = trace {
                t.debts.push(
                    self.committed
                        .turns
                        .iter()
                        .zip(self.schedule.active().iter())
                        .map(|(turn, w)| (turn.debt, turn.age, if turn.live { w } else { 0 }))
                        .collect(),
                );
            }
        });
        self.committed.needs_restart |= self.schedule.restart();
        self.committed.restart(self.schedule.current(), &self.order);
        if let Some(c) = self.comparison.as_mut().filter(|c| c.active) {
            c.frozen.restart(self.schedule.previous(), &self.order);
        }
        self.first_reservation = true;
        self.tentative.total = self.committed.total;
    }
    pub(crate) fn observe(&mut self, i: usize, attempts: u64, cost: u128) {
        let lane = &mut self.lanes[i];
        if let (Some(a), Some(w)) = (
            self.attempts.checked_add(attempts.into()),
            // Reject unrepresentable Q16 work immediately, even when a sibling
            // has not yet been reached and the window cannot settle normally.
            lane.cost
                .checked_add(cost)
                .filter(|&w| w <= u128::MAX / ONE),
        ) {
            self.attempts = a;
            lane.cost = w;
        } else {
            self.damaged = true;
        }
    }
    #[cfg(test)]
    pub(crate) fn pending_reward(&self, i: usize) -> u128 {
        self.lanes[i].reward
    }
    #[cfg(test)]
    pub(crate) fn reward(&mut self, i: usize, gain: u128) {
        self.credit(i, gain, None);
    }
    pub(crate) fn credit(&mut self, i: usize, gain: u128, priority: Option<usize>) {
        if gain == 0 {
            return;
        }
        let lane = &mut self.lanes[i];
        if let Some(level) = priority {
            if lane.priority.is_some_and(|p| p < level) {
                return;
            }
            if lane.priority != priority {
                lane.reward = 0;
                lane.priority = priority;
            }
        } else if lane.priority.is_some() {
            return;
        }

        if let Some(g) = lane.reward.checked_add(gain) {
            lane.reward = g;
        } else {
            self.damaged = true;
        }
    }
    pub(crate) fn redirect(&mut self) -> Option<(usize, crate::SearchChoiceRedirect)> {
        self.comparison.as_mut()?.event.take()
    }
    #[cfg(test)]
    pub(crate) fn freeze_shares(&mut self) {
        if let Some(c) = &mut self.comparison {
            c.active = false;
        }
        self.schedule.stage();
        self.schedule.adjusted.clear();
    }
    #[cfg(test)]
    pub(crate) fn finish(&mut self) -> bool {
        self.finish_observed(false)
    }
    pub(crate) fn finish_observed(&mut self, trace: bool) -> bool {
        if !self.damaged
            && (self.attempts < 8 * self.order.len() as u128
                || self.order.iter().any(|&i| self.lanes[i].cost == 0))
        {
            return false;
        }
        if trace {
            let c = self.comparison.get_or_insert_with(|| {
                Box::new(Comparison {
                    attempts: self.attempts as u64,
                    ..Comparison::default()
                })
            });
            c.active = !c.complete;
        }
        self.schedule.stage();
        if self.damaged || self.update().is_none() {
            self.schedule.adjusted.clear();
            if let Some(c) = &mut self.comparison {
                c.active = false;
            }
            self.lanes.fill_with(Lane::default);
            self.dormant.clear();
            self.active_level = None;
            self.failures += 1;
            self.damaged = false;
        } else if let Some(c) = &mut self.comparison {
            c.active = c.active && self.schedule.changed();
            if c.active && trace {
                c.frozen.turns.clear();
                c.frozen.turns.extend_from_slice(&self.committed.turns);
                c.frozen.total = self.committed.total;
                c.frozen.needs_restart = self.committed.needs_restart;
                c.updated_after = c.attempts;
            }
        }
        self.attempts = 0;
        true
    }
    // The effort denominator is shared: each turn paid for the whole score.
    // Keep distinct numerators, including the comparison-only channel. A dry
    // window decays the last active channel without selecting a new one.
    fn select_level(&mut self, level: Option<usize>) {
        if self.active_level == level {
            return;
        }
        if self.lanes.iter().all(|l| l.gain == 0) && self.dormant.is_empty() {
            self.active_level = level;
            return;
        }
        let slot = self
            .dormant
            .iter()
            .position(|(key, _)| *key == level)
            .unwrap_or_else(|| {
                self.dormant.push((level, vec![0; self.lanes.len()]));
                self.dormant.len() - 1
            });
        let (key, saved) = &mut self.dormant[slot];
        std::mem::swap(key, &mut self.active_level);
        for (lane, stored) in self.lanes.iter_mut().zip(saved) {
            std::mem::swap(&mut lane.gain, stored);
        }
    }

    fn decay_dormant(&mut self) {
        for (_, saved) in &mut self.dormant {
            for gain in saved {
                *gain /= 2;
            }
        }
    }

    fn update(&mut self) -> Option<()> {
        let mut gain = 0u128;
        let mut work = 0u128;
        let dominant = self.lanes.iter().filter_map(|l| l.priority).min();
        if dominant.is_some() || self.lanes.iter().any(|l| l.reward != 0) {
            self.select_level(dominant);
        }
        self.decay_dormant();
        for l in &mut self.lanes {
            if l.priority.take() != dominant {
                l.reward = 0;
            }
            l.gain = (l.gain / 2).checked_add(l.reward.checked_mul(ONE)?)?;
            l.work = (l.work / 2).checked_add(l.cost.checked_mul(ONE)?)?;
            l.cost = 0;
            l.reward = 0;
            gain = gain.checked_add(l.gain)?;
            work = work.checked_add(l.work)?;
        }
        while gain >= LIMIT || work >= LIMIT {
            gain = 0;
            work = 0;
            for l in &mut self.lanes {
                l.gain /= 2;
                l.work /= 2;
                gain += l.gain;
                work += l.work;
            }
            self.decay_dormant();
            self.shifts += 1;
        }
        if gain == 0 || work == 0 {
            self.schedule.adjusted.clear();
            return Some(());
        }
        let n = self.order.len() as u128;
        let mut common = 0;
        for (l, base) in self
            .lanes
            .iter_mut()
            .zip(self.schedule.base.current(&[]).iter())
        {
            // After normalization each product including the Q16 scale is < 2^126.
            let num = (n * l.gain + gain) * work;
            let den = (n * l.work + work) * gain;
            let rate = ((num * ONE + den / 2) / den).clamp(ONE / 2, ONE * 2);
            l.raw = u128::from(base) * rate;
            let mut r = l.raw;
            while r != 0 {
                (common, r) = (r, common % r);
            }
        }
        let mut scale = common;
        loop {
            let rounded = |v: u128| ((v + scale / 2) / scale).max(u128::from(v != 0));
            if self.lanes.iter().map(|l| rounded(l.raw)).sum::<u128>() <= u128::from(u64::MAX) {
                self.schedule.adjusted.clear();
                self.schedule
                    .adjusted
                    .extend(self.lanes.iter().map(|lane| rounded(lane.raw) as u64));
                return Some(());
            }
            scale = scale.checked_mul(2)?;
        }
    }
}
