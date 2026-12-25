//! Logical work at one compiled decision, independent of move labels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) work: Cost,
    pub(crate) speculative_work: Cost,
    pub(crate) attempts: u64,
    pub(crate) failed: u64,
    pub(crate) duplicate: u64,
    pub(crate) speculative: u64,
    pub(crate) evaluated: u64,
    pub(crate) rejected: u64,
    pub(crate) not_doable: u64,
    pub(crate) accepted: u64,
    pub(crate) committed: u64,
    pub(crate) restorations: u64,
    pub(crate) direct_gain: u128,
    pub(crate) incumbent_gains: u64,
    pub(crate) soft_gain: u128,
    pub(crate) comparison_gain: u128,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkReport {
    pub(crate) nodes: Vec<Vec<Counts>>,
    pub(crate) commits: u64,
    #[cfg(test)]
    pub(crate) updates: Vec<(usize, Vec<u64>)>,
    #[cfg(test)]
    pub(crate) consumed: Vec<(usize, usize, u64, bool, Trial)>,
}
/// The unobserved specialization has neither storage nor runtime switches.
pub trait Observe {
    /// Returns storage only in the instrumented specialization.
    fn ledger(&mut self) -> Option<&mut Ledger> {
        None
    }
}
impl Observe for () {}
impl Observe for Ledger {
    fn ledger(&mut self) -> Option<&mut Ledger> {
        Some(self)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cost {
    pub(crate) opens: u128,
    pub(crate) pressure_keys: u128,
    pub(crate) comparisons: u128,
    pub(crate) index_rows: u128,
    pub(crate) probes: u128,
    pub(crate) endpoints: u128,
    pub(crate) scores: u128,
    pub(crate) undos: u128,
}

impl Cost {
    // Every subtotal is a subset of the phase's monotone operation counters.
    pub(crate) fn add_since(&mut self, now: Self, start: Self) {
        self.opens += now.opens - start.opens;
        self.pressure_keys += now.pressure_keys - start.pressure_keys;
        self.comparisons += now.comparisons - start.comparisons;
        self.index_rows += now.index_rows - start.index_rows;
        self.probes += now.probes - start.probes;
        self.endpoints += now.endpoints - start.endpoints;
        self.scores += now.scores - start.scores;
        self.undos += now.undos - start.undos;
    }
}

#[derive(Default)]
struct Pending {
    cost: Cost,
    attempts: u64,
    duplicate: u64,
    yielded: bool,
}

/// One row per decision edge and window slot, reused for the entire phase.
/// A failed pull belongs to the next yield, or to the terminal drain.
pub struct Ledger {
    pub(crate) policies:
        Vec<Option<crate::heuristic::selector::decorator::vec_union::productivity::Productivity>>,
    pub(crate) report: WorkReport,
    pub(crate) meter: Cost,
    offsets: Vec<usize>,
    groups: Vec<Vec<usize>>,
    width: usize,
    pending: Vec<Pending>,
    touched: Vec<Vec<(usize, usize)>>,
    slot: usize,
    winner: Vec<(usize, usize)>,
    selected: Option<usize>,
    pub(crate) protect_effects: bool,
    pub(crate) deferred: bool,
    pub(crate) resume: Vec<Option<usize>>,
    pub(crate) carried: Vec<Cost>,
    pub(crate) node: usize,
    pub(crate) leaf: usize,
}

impl Ledger {
    pub(crate) fn new(layout: Vec<Vec<usize>>, capacity: usize) -> Self {
        let mut report = WorkReport::default();
        let mut offsets = Vec::new();
        let mut groups = Vec::new();
        let mut width = 0;
        for sizes in layout {
            offsets.push(width);
            let mut size = sizes.len();
            groups.push(
                sizes
                    .into_iter()
                    .map(|count| {
                        let base = size;
                        size += count;
                        base
                    })
                    .collect(),
            );
            report.nodes.push(vec![Counts::default(); size]);
            width += size;
        }
        Self {
            policies: (0..report.nodes.len()).map(|_| None).collect(),
            meter: Cost::default(),
            protect_effects: false,
            deferred: false,
            resume: vec![None; report.nodes.len()],
            carried: vec![Cost::default(); report.nodes.len()],
            report,
            offsets,
            groups,
            width,
            pending: (0..width.checked_mul(capacity + 1).unwrap())
                .map(|_| Pending::default())
                .collect(),
            touched: (0..=capacity).map(|_| Vec::with_capacity(width)).collect(),
            slot: 0,
            winner: Vec::with_capacity(width),
            selected: None,
            node: 0,
            leaf: 0,
        }
    }

    pub(crate) fn attempt(&mut self, node: usize, child: usize, yielded: bool, duplicate: bool) {
        let entry = &mut self.pending[self.slot * self.width + self.offsets[node] + child];
        if entry.attempts == 0 {
            self.touched[self.slot].push((node, child));
        }
        entry.attempts = entry.attempts.checked_add(1).unwrap();
        entry.duplicate += u64::from(duplicate);
        entry.yielded |= yielded;
    }

    pub(crate) fn charge(&mut self, node: usize, child: usize, start: Cost) {
        let entry = &mut self.pending[self.slot * self.width + self.offsets[node] + child];
        entry.cost.add_since(self.meter, start);
        entry
            .cost
            .add_since(std::mem::take(&mut self.carried[node]), Cost::default());
    }

    pub(crate) fn trial(&mut self, index: usize, endpoints: u128, scored: bool) {
        for &(node, child) in &self.touched[index] {
            let entry = &mut self.pending[index * self.width + self.offsets[node] + child];
            if entry.yielded {
                entry.cost.endpoints += endpoints;
                entry.cost.scores += u128::from(scored);
                entry.cost.undos += 1;
            }
        }
    }

    pub(crate) fn family(&mut self, family: usize, yielded: bool, duplicate: bool, start: Cost) {
        let base = self.groups[self.node][self.leaf];
        self.attempt(self.node, base + family, yielded, duplicate);
        self.charge(self.node, base + family, start);
    }

    pub(crate) fn slot(&mut self, index: usize) {
        self.slot = index;
    }

    pub(crate) fn consume(&mut self, index: usize, trial: Trial) {
        if let Trial::Retain(id) = trial {
            self.winner.clear();
            self.selected = Some(id);
        }
        for (node, child) in self.touched[index].drain(..) {
            let pending =
                std::mem::take(&mut self.pending[index * self.width + self.offsets[node] + child]);
            let counts = &mut self.report.nodes[node][child];
            if matches!(trial, Trial::Speculative) {
                counts
                    .speculative_work
                    .add_since(pending.cost, Cost::default());
                counts.speculative = counts.speculative.checked_add(pending.attempts).unwrap();
                continue;
            }
            #[cfg(test)]
            self.report
                .consumed
                .push((node, child, pending.attempts, pending.yielded, trial));
            if let Some(policy) = &mut self.policies[node] {
                let c = pending.cost;
                let cost = [
                    c.opens,
                    c.pressure_keys,
                    c.comparisons,
                    c.index_rows,
                    c.probes,
                    c.endpoints,
                    c.scores,
                    c.undos,
                ]
                .into_iter()
                .try_fold(u128::from(pending.attempts), u128::checked_add)
                .unwrap_or(u128::MAX);
                policy.consume(child, pending.yielded);
                policy.observe(child, pending.attempts, cost);
            }
            counts.work.add_since(pending.cost, Cost::default());
            counts.attempts = counts.attempts.checked_add(pending.attempts).unwrap();
            counts.failed += pending.attempts - u64::from(pending.yielded) - pending.duplicate;
            counts.duplicate += pending.duplicate;
            if pending.yielded && matches!(trial, Trial::NotDoable) {
                counts.not_doable += 1;
                continue;
            }
            if !pending.yielded || matches!(trial, Trial::Unscored) {
                continue;
            }
            counts.evaluated += 1;
            if matches!(trial, Trial::Reject) {
                counts.rejected += 1;
            } else {
                counts.accepted += 1;
            }
            if matches!(trial, Trial::Retain(_)) {
                self.winner.push((node, child));
            }
        }
    }

    /// A callback or a preview-relative open cannot be rolled back. Stop
    /// *before* it; slot zero is always a request from the decider.
    pub(crate) fn defer_effect(&mut self) -> bool {
        self.deferred = self.protect_effects && self.slot != 0;
        self.deferred
    }

    pub(crate) fn close_window(&mut self, drained: bool) {
        for i in 0..=self.slot {
            self.consume(
                i,
                if drained && i == self.slot {
                    Trial::Unscored
                } else {
                    Trial::Speculative
                },
            );
        }
        self.slot = 0;
        self.deferred = false;
    }

    pub(crate) fn start_step(&mut self) {
        for policy in self.policies.iter_mut().flatten() {
            policy.restart();
        }
        self.resume.fill(None);
        self.carried.fill(Cost::default());
        self.winner.clear();
        self.selected = None;
    }

    pub(crate) fn commit(&mut self, id: usize, mut visit: impl FnMut(usize, usize, &mut Counts)) {
        assert_eq!(self.selected.take(), Some(id));
        for (node, child) in self.winner.drain(..) {
            let counts = &mut self.report.nodes[node][child];
            counts.committed += 1;
            let previous = counts.direct_gain;
            visit(node, child, counts);
            if let Some(policy) = &mut self.policies[node] {
                policy.reward(child, counts.direct_gain - previous);
            }
        }
        self.report.commits = self.report.commits.checked_add(1).unwrap();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Trial {
    Unscored,
    NotDoable,
    Reject,
    Accepted,
    Retain(usize),
    Speculative,
}
