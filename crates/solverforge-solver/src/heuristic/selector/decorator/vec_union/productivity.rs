//! Per-occurrence direct credit. Only consumed turns survive the step.
const ONE: u128 = 1 << 16;
mod debt;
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
    weight: u64,
}

#[derive(Default)]
struct Traversal {
    turns: Vec<Turn>,
    total: u128,
}

impl Traversal {
    fn new(weights: &[u64]) -> Self {
        Self {
            turns: weights
                .iter()
                .map(|&weight| Turn {
                    weight,
                    ..Turn::default()
                })
                .collect(),
            total: weights.iter().copied().map(u128::from).sum(),
        }
    }

    fn rebase(&mut self, weights: Option<&[u64]>, order: &[usize]) {
        let old = self.total;
        self.total = weights.map_or_else(
            || self.turns.iter().map(|t| u128::from(t.weight)).sum(),
            |w| w.iter().copied().map(u128::from).sum(),
        );
        for (i, t) in self.turns.iter_mut().enumerate() {
            let returning = t.weight == 0;
            if let Some(w) = weights {
                t.weight = w[i];
            }
            t.debt = if returning || t.weight == 0 || old == 0 {
                0
            } else {
                debt::project(t.debt, old, self.total)
            };
        }
        self.center(order);
    }

    fn center(&mut self, order: &[usize]) {
        debt::center(&mut self.turns, order, self.total as i128 * TURN);
    }

    fn next(&mut self, order: &[usize]) -> Option<usize> {
        let overdue = 4 * order.len() as u64;
        if self.total == 0 {
            return None;
        }
        let mut best = None;
        let mut key = (0, i128::MIN);
        for &i in order {
            let t = &mut self.turns[i];
            if t.weight == 0 {
                continue;
            }
            t.debt += i128::from(t.weight) * TURN;
            let score = if t.age >= overdue {
                (t.age, 0)
            } else {
                (0, t.debt)
            };
            if score > key {
                best = Some(i);
                key = score;
            }
            t.age += 1;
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
    weights: Vec<u64>,
    updated_after: u64,
    attempts: u64,
    active: bool,
    complete: bool,
    event: Option<(usize, crate::SearchChoiceRedirect)>,
}

// A dry or reset window uses the frozen weights directly.
fn current<'a>(base: &'a [u64], adjusted: &'a [u64]) -> &'a [u64] {
    if adjusted.is_empty() {
        base
    } else {
        adjusted
    }
}

pub(crate) struct Productivity {
    comparison: Option<Box<Comparison>>,
    base: Vec<u64>,
    adjusted: Vec<u64>,
    order: Vec<usize>,
    lanes: Vec<Lane>,
    active_level: Option<usize>,
    dormant: Vec<(Option<usize>, Vec<u128>)>,
    attempts: u128,
    committed: Traversal,
    tentative: Traversal,
    pub(crate) shifts: u64,
    pub(crate) failures: u64,
    damaged: bool,
}

impl Productivity {
    pub(crate) fn new(base: &[u64], offset: usize, stride: usize) -> Self {
        let enabled = base.iter().filter(|&&w| w != 0).count();
        assert!((2..=65535).contains(&enabled));
        // Filter after seeding: renumbering children would change tie order.
        // Exhaustion is temporary, but a zero base weight never becomes live.
        let mut order = Vec::with_capacity(enabled);
        let mut lane = offset;
        for _ in 0..base.len() {
            if base[lane] != 0 {
                order.push(lane);
            }
            lane += stride;
            if lane >= base.len() {
                lane -= base.len();
            }
        }
        debug_assert_eq!(order.len(), enabled);
        Self {
            comparison: None,
            active_level: None,
            dormant: Vec::new(),
            base: base.to_vec(),
            adjusted: Vec::new(),
            order,
            lanes: base.iter().map(|_| Lane::default()).collect(),
            attempts: 0,
            committed: Traversal::new(base),
            tentative: Traversal::new(base),
            shifts: 0,
            failures: 0,
            damaged: false,
        }
    }
    #[cfg(test)]
    pub(crate) fn turn_order(&self) -> &[usize] {
        &self.order
    }
    pub(crate) fn weights(&self) -> &[u64] {
        current(&self.base, &self.adjusted)
    }
    pub(crate) fn reserve(&mut self) -> Option<usize> {
        self.tentative.next(&self.order)
    }
    pub(crate) fn exhausted(&mut self, i: usize) {
        self.tentative.turns[i].weight = 0;
        self.tentative.rebase(None, &self.order);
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
            .next(&self.order)
            .expect("a consumed turn must be live");
        if let Some(c) = &mut self.comparison {
            c.attempts += 1;
            if c.active {
                let other = c
                    .frozen
                    .next(&self.order)
                    .expect("matching prefixes have identical live lanes");
                if actual != other {
                    let weights = current(&self.base, &self.adjusted);
                    c.event = Some((
                        actual,
                        crate::SearchChoiceRedirect {
                            updated_after: c.updated_after,
                            attempt: c.attempts,
                            previous_lane: other,
                            before: (
                                c.weights[actual],
                                c.weights.iter().copied().map(u128::from).sum(),
                            ),
                            after: (
                                weights[actual],
                                weights.iter().copied().map(u128::from).sum(),
                            ),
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
            c.frozen.turns[i].weight = 0;
            c.frozen.rebase(None, &self.order);
        }
        self.committed.turns[i].weight = 0;
        self.committed.rebase(None, &self.order);
    }
    pub(crate) fn restart(&mut self) {
        #[cfg(test)]
        crate::stats::choice::TURN_TRACE.with_borrow_mut(|trace| {
            if let Some(t) = trace {
                t.debts.push(
                    self.committed
                        .turns
                        .iter()
                        .map(|turn| (turn.debt, turn.age, turn.weight))
                        .collect(),
                );
            }
        });
        let weights = current(&self.base, &self.adjusted);
        if self
            .committed
            .turns
            .iter()
            .zip(weights)
            .any(|(t, &w)| t.weight != w)
        {
            self.committed.rebase(Some(weights), &self.order);
        }
        if let Some(c) = self.comparison.as_mut().filter(|c| c.active) {
            if c.frozen
                .turns
                .iter()
                .zip(&c.weights)
                .any(|(t, &w)| t.weight != w)
            {
                c.frozen.rebase(Some(&c.weights), &self.order);
            }
        }
        self.tentative.turns.copy_from_slice(&self.committed.turns);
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
        self.adjusted.clear();
        if let Some(c) = &mut self.comparison {
            c.active = false;
        }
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
            if !c.complete {
                c.frozen.turns.clear();
                c.frozen.turns.extend_from_slice(&self.committed.turns);
                c.frozen.total = self.committed.total;
                c.weights.clear();
                c.weights
                    .extend_from_slice(current(&self.base, &self.adjusted));
                c.updated_after = c.attempts;
                c.active = true;
            }
        }
        if self.damaged || self.update().is_none() {
            if let Some(c) = &mut self.comparison {
                c.active = false;
            }
            self.lanes.fill_with(Lane::default);
            self.dormant.clear();
            self.active_level = None;
            self.adjusted.clear();
            self.failures += 1;
            self.damaged = false;
        } else if let Some(c) = &mut self.comparison {
            c.active &= c.weights != current(&self.base, &self.adjusted);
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
            self.adjusted.clear();
            return Some(());
        }
        let n = self.order.len() as u128;
        let mut common = 0;
        for (l, &base) in self.lanes.iter_mut().zip(&self.base) {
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
                self.adjusted.clear();
                self.adjusted
                    .extend(self.lanes.iter().map(|lane| rounded(lane.raw) as u64));
                return Some(());
            }
            scale = scale.checked_mul(2)?;
        }
    }
}
