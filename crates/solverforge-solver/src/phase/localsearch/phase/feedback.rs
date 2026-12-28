//! Score credit belongs to the committed path, after incumbent publication.
use crate::heuristic::selector::move_selector::SearchBias;
use crate::stats::choice::{Counts, Ledger, Observe};
use solverforge_core::score::{Score, ScoreLevel};

pub(super) trait Feedback<Sc: Score>: Observe {
    fn bias(&self) -> SearchBias {
        SearchBias::Ordinary
    }
    fn fingerprint(&mut self, _key: u64) {}
    fn region(&mut self, _region: Option<(usize, usize)>) {}
    fn begin_step(&mut self, _score: Sc) {}
    fn finish_step(&mut self) -> Option<bool> {
        None
    }
    fn committed(&mut self, id: usize, previous: Sc, incumbent: Sc, selected: Sc, best: Option<Sc>);
}

impl<Sc: Score> Feedback<Sc> for () {
    #[inline(always)]
    fn committed(&mut self, _: usize, _: Sc, _: Sc, _: Sc, _: Option<Sc>) {}
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Context {
    Progress,
    Repair,
    Plateau,
}

struct Inactive<Sc> {
    promoted: bool,
    policies:
        Vec<Option<crate::heuristic::selector::decorator::vec_union::productivity::Productivity>>,
    maxima: Vec<Vec<Option<Sc>>>,
}

// These keys are hints only. Keeping a bounded prefix length also makes
// zero a valid fingerprint, including on the very first commit.
#[derive(Default)]
struct Recent {
    keys: [u64; 16],
    next: usize,
    len: usize,
}

impl Recent {
    fn insert(&mut self, key: u64) -> bool {
        let seen = self.keys[..self.len].contains(&key);
        self.keys[self.next] = key;
        self.next = (self.next + 1) % self.keys.len();
        self.len = (self.len + 1).min(self.keys.len());
        seen
    }
}

pub(super) struct History<Sc> {
    recent: Recent,
    fingerprint: Option<u64>,
    context: Context,
    inactive: [Option<Inactive<Sc>>; 3],
    drought: u8,
    acceptor_progress: bool,
    promoted: bool,
    region: Option<(usize, usize)>,
    last: Option<(usize, usize)>,
    preference: SearchBias,
    pub(super) ledger: Ledger,
    maxima: Vec<Vec<Option<Sc>>>,
}

impl<Sc: Score> History<Sc> {
    pub(super) fn new(layout: Vec<Vec<usize>>, capacity: usize) -> Self {
        let ledger = Ledger::new(layout, capacity);
        let maxima = ledger
            .report
            .nodes
            .iter()
            .map(|row| vec![None; row.len()])
            .collect();
        Self {
            ledger,
            maxima,
            recent: Recent::default(),
            fingerprint: None,
            context: Context::Progress,
            inactive: [None, None, None],
            drought: 0,
            acceptor_progress: false,
            promoted: false,
            region: None,
            last: None,
            preference: SearchBias::Ordinary,
        }
    }
}

impl<Sc> Observe for History<Sc> {
    fn ledger(&mut self) -> Option<&mut Ledger> {
        Some(&mut self.ledger)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Progress {
    level: Option<(usize, ScoreLevel, i128)>,
    incumbent: bool,
    restored: bool,
    improved: bool,
}

impl Progress {
    fn classify<Sc: Score>(previous: Sc, incumbent: Sc, selected: Sc, best: Option<Sc>) -> Self {
        let promoted =
            best.is_some_and(|score| score == selected && score.compare(&incumbent).is_gt());
        let baseline = if promoted { incumbent } else { previous };
        let improved = selected.compare(&baseline).is_gt();
        let restored = !previous.is_feasible() && selected.is_feasible();
        // A custom ordering may disagree with the indexed representation.
        // Never attribute such an event to a synthetic score level.
        let level = if improved && Sc::has_lexicographic_levels() {
            (0..Sc::levels_count())
                .find_map(|index| {
                    let delta = i128::from(selected.level_number(index))
                        - i128::from(baseline.level_number(index));
                    (delta != 0).then(|| (index, Sc::level_label(index), delta))
                })
                .filter(|&(_, _, delta)| delta > 0)
        } else {
            None
        };
        Self {
            level,
            incumbent: promoted,
            restored,
            improved,
        }
    }

    fn record<Sc: Score>(&self, selected: Sc, maximum: &mut Option<Sc>, counts: &mut Counts) {
        let fresh = maximum.is_none_or(|old| selected.compare(&old).is_gt());
        if fresh {
            *maximum = Some(selected);
        }
        // A repair window survives excursions into feasible search. Returning
        // to the same score is still a restoration, but earns no extra credit.
        let gain = if self.incumbent || (fresh && self.restored) {
            4
        } else if fresh && self.improved {
            1
        } else {
            0
        };
        counts.restorations += u64::from(self.restored);
        counts.incumbent_gains += u64::from(self.incumbent);
        counts.direct_gain += gain;
        match self.level {
            Some((_, ScoreLevel::Soft, _)) => counts.soft_gain += gain,
            None => counts.comparison_gain += gain,
            _ => {}
        }
    }
}

impl<Sc: Score> Feedback<Sc> for History<Sc> {
    fn fingerprint(&mut self, key: u64) {
        self.fingerprint = Some(key);
    }
    fn region(&mut self, region: Option<(usize, usize)>) {
        self.region = region;
    }
    fn bias(&self) -> SearchBias {
        if !self.ledger.protect_effects || self.context == Context::Repair {
            return SearchBias::Ordinary;
        }
        match self.drought {
            0 => self.preference,
            1 => SearchBias::Broaden,
            _ => SearchBias::Escape,
        }
    }
    fn begin_step(&mut self, score: Sc) {
        if self.ledger.protect_effects {
            let next = if !score.is_feasible() {
                Context::Repair
            } else if self.drought >= 2 {
                Context::Plateau
            } else {
                Context::Progress
            };
            if next != self.context {
                // Move the entire partial window, including fairness debt. Only
                // the first entry into a context needs fresh storage.
                let mut incoming =
                    self.inactive[next as usize]
                        .take()
                        .unwrap_or_else(|| Inactive {
                            promoted: false,
                            policies: (0..self.ledger.policies.len()).map(|_| None).collect(),
                            maxima: self
                                .maxima
                                .iter()
                                .map(|row| vec![None; row.len()])
                                .collect(),
                        });
                std::mem::swap(&mut self.promoted, &mut incoming.promoted);
                std::mem::swap(&mut self.maxima, &mut incoming.maxima);
                std::mem::swap(&mut self.ledger.policies, &mut incoming.policies);
                self.inactive[self.context as usize] = Some(incoming);
                self.ledger.report.context_changes += 1;
                self.context = next;
                self.recent = Recent::default();
            }
        }
        self.ledger.start_step();
    }
    fn finish_step(&mut self) -> Option<bool> {
        let mut completed = false;
        for (i, p) in self.ledger.policies.iter_mut().enumerate() {
            let Some(policy) = p.as_mut() else { continue };
            if self.ledger.trace_turns {
                if let Some((lane, mut event)) = policy.redirect() {
                    let (node, base) = if i < self.maxima.len() {
                        (i, 0)
                    } else {
                        self.ledger.families[i - self.maxima.len()]
                    };
                    event.previous_lane += base;
                    self.ledger
                        .report
                        .redirects
                        .entry((node, base + lane))
                        .or_insert(event);
                }
            }
            let failures = policy.failures;
            if policy.finish_observed(self.ledger.trace_turns) {
                // A discarded window clears its own maxima but is not a dry
                // observation for stagnation or acceptor calibration.
                if policy.failures != failures {
                    tracing::error!(
                        occurrence = i, context = ?self.context,
                        "adaptive work or reward overflow; discarded history and restored base weights"
                    );
                } else {
                    completed = true;
                }
                #[cfg(test)]
                self.ledger
                    .report
                    .updates
                    .push((i, policy.weights().to_vec()));
                #[cfg(test)]
                if crate::stats::choice::FREEZE_SHARES.get() {
                    policy.freeze_shares();
                }
                if i < self.maxima.len() {
                    self.maxima[i].fill(None);
                } else {
                    let (node, base) = self.ledger.families[i - self.maxima.len()];
                    self.maxima[node]
                        [base..base + crate::phase::construction::grouped_scalar::FAMILY_COUNT]
                        .fill(None);
                }
            }
        }
        if !completed {
            return None;
        }
        // Unlike lane histories, the acceptor keeps sampling across context
        // switches. Deliver each improvement to the sample that contains it.
        let progress =
            std::mem::take(&mut self.acceptor_progress) || self.context == Context::Repair;
        if self.context != Context::Repair {
            // The winning commit already reset drought. A suspended window
            // can close after newer dry windows; never clear them twice.
            if !self.promoted {
                self.drought = (self.drought + 1).min(2);
            }
            self.promoted = false;
        }
        Some(progress)
    }
    fn committed(
        &mut self,
        id: usize,
        previous: Sc,
        incumbent: Sc,
        selected: Sc,
        best: Option<Sc>,
    ) {
        let progress = Progress::classify(previous, incumbent, selected, best);
        let region = self.region.take();
        let repeated = self
            .fingerprint
            .take()
            .is_some_and(|key| self.recent.insert(key));
        self.preference = match region {
            Some((d, r)) if progress.incumbent || progress.restored => SearchBias::Focus(d, r),
            _ if !progress.incumbent
                && !progress.restored
                && selected.compare(&previous).is_eq()
                && (repeated || (region.is_some() && region == self.last)) =>
            {
                SearchBias::Broaden
            }
            _ => SearchBias::Ordinary,
        };
        self.last = region;
        if progress.incumbent || progress.restored {
            self.drought = 0;
            self.acceptor_progress = true;
            self.promoted = self.context != Context::Repair;
        }
        let priority = if self.context == Context::Repair {
            progress.level.map(|(i, _, _)| i)
        } else {
            None
        };
        self.ledger.commit(id, priority, |node, child, counts| {
            progress.record(selected, &mut self.maxima[node][child], counts);
        });
    }
}

#[cfg(test)]
#[path = "tests/feedback.rs"]
mod tests;
