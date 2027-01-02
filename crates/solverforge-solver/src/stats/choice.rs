//! Logical work at one compiled decision, independent of move labels.
mod intervals;
mod layout;
mod membership;
mod penalties;
#[cfg(test)]
mod tests;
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
    pub(crate) credited_commits: u64,
    pub(crate) repeated_fingerprints: u64,
    pub(crate) repair_commits: u64,
    pub(crate) plateau_commits: u64,
    pub(crate) direct_gain: u128,
    pub(crate) incumbent_gains: u64,
    pub(crate) soft_gain: u128,
    pub(crate) comparison_gain: u128,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkReport {
    pub(crate) nodes: Vec<Vec<Counts>>,
    pub(crate) context_changes: u64,
    pub(crate) redirects: std::collections::BTreeMap<(usize, usize), crate::SearchChoiceRedirect>,
    pub(crate) shares: Vec<Vec<Option<(u64, u128)>>>,
    pub(crate) commits: u64,
    #[cfg(test)]
    pub(crate) updates: Vec<(usize, Vec<u64>)>,
    #[cfg(test)]
    pub(crate) consumed: Vec<(usize, usize, u64, bool, Trial)>,
}
/// The unobserved specialization has neither storage nor runtime switches.
pub trait Observe {
    /// Only observers guaranteed never to stop may omit cancellation latches.
    const CAN_STOP: bool = true;

    /// Check external control while scanning nested candidates.
    fn stopped(&mut self) -> bool {
        false
    }

    /// Physical work remains visible even when nested decisions are suppressed.
    fn meter(&mut self) -> Option<&mut Cost> {
        self.ledger().map(|w| &mut w.meter)
    }

    /// Returns storage only in the instrumented specialization.
    fn ledger(&mut self) -> Option<&mut Ledger> {
        None
    }
}
// Ranking and internal slot selection are not additional policy decisions.
pub(crate) struct ControlOnly<'a, W>(pub(crate) &'a mut W);
impl<W: Observe> Observe for ControlOnly<'_, W> {
    const CAN_STOP: bool = W::CAN_STOP;

    fn stopped(&mut self) -> bool {
        self.0.stopped()
    }
    fn meter(&mut self) -> Option<&mut Cost> {
        self.0.meter()
    }
}

impl Observe for () {
    const CAN_STOP: bool = false;
}
impl Observe for Ledger {
    fn ledger(&mut self) -> Option<&mut Ledger> {
        Some(self)
    }
}

/// Physical work charged to a compiled choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cost {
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
struct IntervalRank {
    next: usize,
    advanced: bool,
}

#[derive(Default)]
struct Pending {
    cost: Cost,
    attempts: u64,
    duplicate: u64,
    yielded: bool,
    interval: bool,
}

// A pull may be requested even though its parallel trial is discarded.
// Keep the trial separate until the ordered decision, once per window slot.
#[derive(Default)]
struct TrialCost {
    edits: u64,
    scores: u128,
    endpoints: u128,
    undos: u64,
}

impl TrialCost {
    fn add_to(&self, cost: &mut Cost) {
        cost.probes += u128::from(self.edits);
        cost.scores += self.scores;
        cost.endpoints += self.endpoints;
        cost.undos += u128::from(self.undos);
    }
}

struct Turn {
    touched: Vec<(usize, usize)>,
    trial: TrialCost,
}

/// One row per decision edge and window slot, reused for the entire phase.
/// A failed pull belongs to the next yield, or to the terminal drain.
pub struct Ledger {
    interval_ranks: Vec<IntervalRank>,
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
    turns: Vec<Turn>,
    slot: usize,
    winner: Vec<(usize, usize)>,
    selected: Option<usize>,
    pub(crate) trace_turns: bool,
    pub(crate) protect_effects: bool,
    pub(crate) extended_escape: bool,
    pub(crate) deferred: bool,
    pub(crate) resume: Vec<Option<usize>>,
    pub(crate) carried: Vec<Cost>,
    pub(crate) node: usize,
    pub(crate) leaf: usize,
}

impl Ledger {
    pub(crate) fn attempt(&mut self, node: usize, child: usize, yielded: bool, duplicate: bool) {
        let entry = &mut self.pending[self.slot * self.width + self.offsets[node] + child];
        if entry.attempts == 0 {
            self.turns[self.slot].touched.push((node, child));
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
        let trial = &mut self.turns[index].trial;
        trial.edits += edits;
        trial.scores += u128::from(scores);
    }

    pub(crate) fn trial(&mut self, index: usize, endpoints: u128, scored: bool) {
        let trial = &mut self.turns[index].trial;
        trial.endpoints += endpoints;
        trial.scores += u128::from(scored);
        trial.undos += 1;
    }

    pub(crate) fn interrupt_before_trial(&mut self, index: usize) {
        let turn = &mut self.turns[index];
        let discarded = std::mem::take(&mut turn.trial);
        for &(node, child) in &turn.touched {
            if self.pending[index * self.width + self.offsets[node] + child].yielded {
                discarded.add_to(&mut self.report.nodes[node][child].speculative_work);
            }
        }
        self.consume(index, Trial::Unscored);
    }

    pub(crate) fn choose_family(&mut self, offset: usize) -> Option<usize> {
        let base = self.groups[self.node][self.leaf].expect("assignment family layout");
        let (id, _) = self.family_edge[self.offsets[self.node] + base]?;
        let policy = self.policies[self.report.nodes.len() + id].get_or_insert_with(|| {
            use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
            crate::heuristic::selector::decorator::vec_union::productivity::Productivity::equal(
                FAMILY_COUNT,
                offset % FAMILY_COUNT,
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
        for &(node, leaf) in &self.turns[index].touched {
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
        let turn = &mut self.turns[index];
        let cost = std::mem::take(&mut turn.trial);
        for (node, child) in turn.touched.drain(..) {
            let mut pending =
                std::mem::take(&mut self.pending[index * self.width + self.offsets[node] + child]);
            if pending.yielded {
                cost.add_to(&mut pending.cost);
            }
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
            if pending.interval {
                self.interval_ranks[key - rows].advance();
            }
            if let Some(Some(policy)) = self.policies.get_mut(key) {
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
            let total = policy.shares().map(u128::from).sum();
            for (lane, weight) in policy.shares().enumerate() {
                self.report.shares[node][base + lane] = Some((weight, total));
            }
        }
        self.report
    }

    pub(crate) fn start_step(&mut self) {
        for rank in &mut self.interval_ranks {
            rank.advanced = false;
        }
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
            if let Some(Some(policy)) = self.policies.get_mut(key) {
                let gain = counts.direct_gain - previous;
                policy.credit(lane, gain, priority);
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
