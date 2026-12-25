//! Score credit belongs to the committed path, after incumbent publication.
use crate::stats::choice::{Counts, Ledger, Observe};
use solverforge_core::score::{Score, ScoreLevel};

pub(super) trait Feedback<Sc: Score>: Observe {
    fn finish_step(&mut self) {}
    fn committed(&mut self, id: usize, previous: Sc, incumbent: Sc, selected: Sc, best: Option<Sc>);
}

impl<Sc: Score> Feedback<Sc> for () {
    #[inline(always)]
    fn committed(&mut self, _: usize, _: Sc, _: Sc, _: Sc, _: Option<Sc>) {}
}

pub(super) struct History<Sc> {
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
        Self { ledger, maxima }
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
        let level = if improved {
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
        let gain = if self.incumbent || self.restored {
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
    fn finish_step(&mut self) {
        for (i, p) in self.ledger.policies.iter_mut().enumerate() {
            if p.as_mut().is_some_and(|p| p.finish()) {
                #[cfg(test)]
                self.ledger
                    .report
                    .updates
                    .push((i, p.as_ref().unwrap().weights().to_vec()));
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
        self.ledger.commit(id, |node, child, counts| {
            progress.record(selected, &mut self.maxima[node][child], counts);
        });
    }
}

#[cfg(test)]
#[path = "tests/feedback.rs"]
mod tests;
