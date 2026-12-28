//! Logical work at one compiled decision, independent of move labels.
#[cfg(test)]
pub(crate) mod delayed;
mod membership;
mod penalties;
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
    #[cfg(test)]
    pub(crate) transferred: u64,
    pub(crate) nodes: Vec<Vec<Counts>>,
    pub(crate) context_changes: u64,
    pub(crate) redirects: std::collections::BTreeMap<(usize, usize), crate::SearchChoiceRedirect>,
    pub(crate) shares: Vec<Vec<Option<(u64, u64)>>>,
    pub(crate) commits: u64,
    #[cfg(test)]
    pub(crate) updates: Vec<(usize, Vec<u64>)>,
    #[cfg(test)]
    pub(crate) consumed: Vec<(usize, usize, u64, bool, Trial)>,
}
/// The unobserved specialization has neither storage nor runtime switches.
pub trait Observe {
    /// Check external control while scanning nested candidates.
    fn stopped(&mut self) -> bool {
        false
    }

    /// Returns storage only in the instrumented specialization.
    fn ledger(&mut self) -> Option<&mut Ledger> {
        None
    }
}
// Ranking and internal slot selection are not additional policy decisions.
pub(crate) struct ControlOnly<'a, W>(pub(crate) &'a mut W);
impl<W: Observe> Observe for ControlOnly<'_, W> {
    fn stopped(&mut self) -> bool {
        self.0.stopped()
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
    #[cfg(test)]
    pub(crate) study: Option<delayed::Study>,
    pub(crate) membership: membership::Membership,
    pub(crate) penalties: penalties::Penalties,
    pub(crate) sequences: Vec<solverforge_scoring::SequenceMember>,
    pub(crate) families: Vec<(usize, usize)>,
    family_edge: Vec<Option<(usize, usize)>>,
    pub(crate) learn_family: bool,
    pub(crate) policies:
        Vec<Option<crate::heuristic::selector::decorator::vec_union::productivity::Productivity>>,
    pub(crate) report: WorkReport,
    pub(crate) meter: Cost,
    offsets: Vec<usize>,
    groups: Vec<Vec<Option<usize>>>,
    width: usize,
    pending: Vec<Pending>,
    touched: Vec<Vec<(usize, usize)>>,
    slot: usize,
    winner: Vec<(usize, usize)>,
    selected: Option<usize>,
    pub(crate) trace_turns: bool,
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
        let mut families = Vec::new();
        let mut family_edge = Vec::new();
        for sizes in layout {
            offsets.push(width);
            let mut size = sizes.len();
            family_edge.resize(width + size, None);
            groups.push(
                sizes
                    .into_iter()
                    .map(|count| {
                        if count == 0 {
                            return None;
                        }
                        let base = size;
                        let id = families.len();
                        families.push((report.nodes.len(), base));
                        family_edge.extend((0..count).map(|i| Some((id, i))));
                        size += count;
                        Some(base)
                    })
                    .collect(),
            );
            report.nodes.push(vec![Counts::default(); size]);
            width += size;
        }
        Self {
            #[cfg(test)]
            study: delayed::ENABLED.get().then(delayed::Study::default),
            policies: (0..report.nodes.len() + families.len())
                .map(|_| None)
                .collect(),
            families,
            family_edge,
            learn_family: false,
            membership: membership::Membership::default(),
            penalties: penalties::Penalties::default(),
            sequences: Vec::new(),
            meter: Cost::default(),
            trace_turns: false,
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

    pub(crate) fn repair(&mut self, index: usize, edits: u64, scores: u64) {
        if edits == 0 && scores == 0 {
            return;
        }
        for &(node, child) in &self.touched[index] {
            let entry = &mut self.pending[index * self.width + self.offsets[node] + child];
            if entry.yielded {
                entry.cost.probes += u128::from(edits);
                entry.cost.scores += u128::from(scores);
            }
        }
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

    pub(crate) fn choose_family(&mut self, offset: usize) -> Option<usize> {
        let base = self.groups[self.node][self.leaf].expect("assignment family layout");
        let (id, _) = self.family_edge[self.offsets[self.node] + base]?;
        let policy = self.policies[self.report.nodes.len() + id].get_or_insert_with(|| {
            use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
            crate::heuristic::selector::decorator::vec_union::productivity::Productivity::new(
                &[1; FAMILY_COUNT],
                offset % FAMILY_COUNT,
                1,
            )
        });
        policy.reserve()
    }

    pub(crate) fn family(&mut self, family: usize, yielded: bool, duplicate: bool, start: Cost) {
        let base = self.groups[self.node][self.leaf].expect("assignment family layout");
        if self.learn_family && !yielded && !duplicate {
            let (id, _) = self.family_edge[self.offsets[self.node] + base].unwrap();
            self.policies[self.report.nodes.len() + id]
                .as_mut()
                .unwrap()
                .exhausted(family);
        }
        self.attempt(self.node, base + family, yielded, duplicate);
        self.charge(self.node, base + family, start);
    }

    // A group can try the same family repeatedly before yielding a unique
    // candidate. Replay the deterministic turns from bounded counts, without
    // storing proposals or calling the generator a second time.
    fn settle_families(&mut self, index: usize) {
        use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
        for &(node, leaf) in &self.touched[index] {
            let Some(&Some(base)) = self.groups[node].get(leaf) else {
                continue;
            };
            let start = self.offsets[node] + base;
            let Some(Some((id, 0))) = self.family_edge.get(start).copied() else {
                continue;
            };
            if self.families[id] != (node, base) {
                continue;
            }
            let Some(policy) = &mut self.policies[self.report.nodes.len() + id] else {
                continue;
            };
            let start = index * self.width + start;
            let entries = &self.pending[start..start + FAMILY_COUNT];
            let mut left: [u64; FAMILY_COUNT] = std::array::from_fn(|i| entries[i].attempts);
            for _ in 0..left.iter().sum::<u64>() {
                let i = policy.next_consumed();
                left[i] = left[i].checked_sub(1).expect("family traversal diverged");
                if left[i] == 0 && !entries[i].yielded && entries[i].attempts > entries[i].duplicate
                {
                    policy.drop_consumed(i);
                }
            }
        }
    }
    pub(crate) fn slot(&mut self, index: usize) {
        self.slot = index;
    }

    pub(crate) fn consume(&mut self, index: usize, trial: Trial) {
        if let Trial::Retain(id) = trial {
            self.winner.clear();
            self.selected = Some(id);
        }
        if self.protect_effects && !matches!(trial, Trial::Speculative) {
            self.settle_families(index);
        }
        let rows = self.report.nodes.len();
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
            let (key, lane) = self.family_edge[self.offsets[node] + child]
                .map_or((node, child), |(id, i)| (rows + id, i));
            if let Some(policy) = &mut self.policies[key] {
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
                if key == node {
                    policy.consume(child, pending.yielded);
                }
                policy.observe(lane, pending.attempts, cost);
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

    pub(crate) fn into_report(mut self) -> WorkReport {
        let rows = self.report.nodes.len();
        self.report.shares = self
            .report
            .nodes
            .iter()
            .map(|row| vec![None; row.len()])
            .collect();
        for (index, policy) in self.policies.iter().enumerate() {
            let Some(policy) = policy else { continue };
            let (node, base) = if index < rows {
                (index, 0)
            } else {
                self.families[index - rows]
            };
            let weights = policy.weights();
            let total = weights
                .iter()
                .copied()
                .try_fold(0_u64, u64::checked_add)
                .expect("bounded scheduler weights");
            for (lane, &weight) in weights.iter().enumerate() {
                self.report.shares[node][base + lane] = Some((weight, total));
            }
        }
        self.report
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

    pub(crate) fn commit(
        &mut self,
        id: usize,
        priority: Option<usize>,
        mut visit: impl FnMut(usize, usize, &mut Counts),
    ) {
        assert_eq!(self.selected.take(), Some(id));
        let rows = self.report.nodes.len();
        for (node, child) in self.winner.drain(..) {
            let counts = &mut self.report.nodes[node][child];
            counts.committed += 1;
            let previous = counts.direct_gain;
            visit(node, child, counts);
            let (key, lane) = self.family_edge[self.offsets[node] + child]
                .map_or((node, child), |(id, i)| (rows + id, i));
            if let Some(policy) = &mut self.policies[key] {
                let gain = counts.direct_gain - previous;
                #[cfg(test)]
                if let Some(prior) = self
                    .study
                    .as_mut()
                    .and_then(|s| s.recipient(key, lane, gain))
                {
                    self.report.transferred += 1;
                    policy.credit(prior, 1, priority);
                    policy.credit(lane, gain - 1, priority);
                    continue;
                }
                policy.credit(lane, gain, priority);
            }
        }
        #[cfg(test)]
        if let Some(study) = &mut self.study {
            study.finish();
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
#[cfg(test)]
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct TurnTrace {
    pub(crate) seeds: Vec<u64>,
    pub(crate) debts: Vec<Vec<(i128, u64, u64)>>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static FREEZE_SHARES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static TURN_TRACE: std::cell::RefCell<Option<TurnTrace>> = const { std::cell::RefCell::new(None) };
}
