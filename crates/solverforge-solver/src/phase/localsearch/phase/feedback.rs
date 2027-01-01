//! Score credit belongs to the committed path, after incumbent publication.
use crate::heuristic::selector::move_selector::SearchBias;
use crate::stats::choice::{Counts, Ledger, Observe};
use solverforge_core::score::{Score, ScoreLevel};

#[cfg(test)]
thread_local! {
    static LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HISTORIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static POLICY_CAPACITY: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LIVE_POLICIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
impl Ledger {
    pub(crate) fn record_choice_layout() {
        LAYOUTS.set(LAYOUTS.get() + 1);
    }

    pub(crate) fn take_feedback_storage() -> (usize, usize, usize, usize) {
        (
            LAYOUTS.take(),
            HISTORIES.take(),
            LIVE_POLICIES.take(),
            POLICY_CAPACITY.take(),
        )
    }
}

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
    #[cfg(test)]
    pub(super) fn new(layout: Vec<Vec<usize>>, capacity: usize) -> Self {
        Self::for_search(layout, capacity, true)
    }

    pub(super) fn for_search(layout: Vec<Vec<usize>>, capacity: usize, adaptive: bool) -> Self {
        #[cfg(test)]
        HISTORIES.set(HISTORIES.get() + 1);
        Self {
            ledger: Ledger::for_search(layout, capacity, adaptive),
            maxima: Vec::new(),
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

// Even a static trace reports fresh gains. Retain scores only for edges
// actually committed, never for a merely opened or speculative choice.
fn maximum<Sc>(maxima: &mut Vec<Vec<Option<Sc>>>, node: usize, child: usize) -> &mut Option<Sc> {
    if node >= maxima.len() {
        maxima.resize_with(node + 1, Vec::new);
    }
    let row = &mut maxima[node];
    if child >= row.len() {
        row.resize_with(child + 1, || None);
    }
    &mut row[child]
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
        counts.credited_commits += u64::from(gain != 0);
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
                            maxima: Vec::new(),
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
        self.ledger.extended_escape =
            self.ledger.protect_effects && self.context == Context::Plateau && self.drought >= 16;
        self.ledger.start_step();
    }
    fn finish_step(&mut self) -> Option<bool> {
        #[cfg(test)]
        POLICY_CAPACITY.set(self.ledger.policies.capacity());
        let rows = self.ledger.report.nodes.len();
        let mut completed = false;
        for (i, p) in self.ledger.policies.iter_mut().enumerate() {
            let Some(policy) = p.as_mut() else { continue };
            #[cfg(test)]
            LIVE_POLICIES.set(LIVE_POLICIES.get() + 1);
            if self.ledger.trace_turns {
                if let Some((lane, mut event)) = policy.redirect() {
                    let (node, base) = if i < rows {
                        (i, 0)
                    } else {
                        self.ledger.families[i - rows]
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
                self.ledger.report.updates.push((i, policy.weights()));
                #[cfg(test)]
                if crate::stats::choice::FREEZE_SHARES.get() {
                    policy.freeze_shares();
                }
                if i < rows {
                    if let Some(row) = self.maxima.get_mut(i) {
                        row.fill(None);
                    }
                } else {
                    let (node, base) = self.ledger.families[i - rows];
                    if let Some(row) = self.maxima.get_mut(node) {
                        row.iter_mut()
                            .skip(base)
                            .take(crate::phase::construction::grouped_scalar::FAMILY_COUNT)
                            .for_each(|maximum| *maximum = None);
                    }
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
                self.drought = self.drought.saturating_add(1);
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
            counts.repeated_fingerprints += u64::from(repeated);
            counts.repair_commits += u64::from(self.context == Context::Repair);
            counts.plateau_commits += u64::from(self.context == Context::Plateau);
            progress.record(selected, maximum(&mut self.maxima, node, child), counts);
        });
    }
}

#[cfg(test)]
#[path = "tests/feedback.rs"]
mod tests;
