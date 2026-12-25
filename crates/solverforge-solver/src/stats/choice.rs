//! Logical work at one compiled decision, independent of move labels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) attempts: u64,
    pub(crate) failed: u64,
    pub(crate) duplicate: u64,
    pub(crate) speculative: u64,
    pub(crate) evaluated: u64,
    pub(crate) rejected: u64,
    pub(crate) not_doable: u64,
    pub(crate) accepted: u64,
    pub(crate) committed: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkReport {
    pub(crate) nodes: Vec<Vec<Counts>>,
    pub(crate) commits: u64,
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

#[derive(Default)]
struct Pending {
    attempts: u64,
    duplicate: u64,
    yielded: bool,
}

/// One row per decision edge and window slot, reused for the entire phase.
/// A failed pull belongs to the next yield, or to the terminal drain.
pub struct Ledger {
    pub(crate) report: WorkReport,
    offsets: Vec<usize>,
    groups: Vec<Vec<usize>>,
    width: usize,
    pending: Vec<Pending>,
    touched: Vec<Vec<(usize, usize)>>,
    slot: usize,
    winner: Vec<(usize, usize)>,
    selected: Option<usize>,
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

    pub(crate) fn family(&mut self, family: usize, yielded: bool, duplicate: bool) {
        let base = self.groups[self.node][self.leaf];
        self.attempt(self.node, base + family, yielded, duplicate);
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
                counts.speculative = counts.speculative.checked_add(pending.attempts).unwrap();
                continue;
            }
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
    }

    pub(crate) fn start_step(&mut self) {
        self.winner.clear();
        self.selected = None;
    }

    pub(crate) fn commit(&mut self, id: usize) {
        assert_eq!(self.selected.take(), Some(id));
        for (node, child) in self.winner.drain(..) {
            self.report.nodes[node][child].committed += 1;
        }
        self.report.commits = self.report.commits.checked_add(1).unwrap();
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Trial {
    Unscored,
    NotDoable,
    Reject,
    Accepted,
    Retain(usize),
    Speculative,
}
