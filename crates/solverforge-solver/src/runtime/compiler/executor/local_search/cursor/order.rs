use super::*;
use crate::stats::choice::{Cost, Ledger, Observe};

// Keep one leaf dispatch specialization for streamed and ranked discovery.
// A ranked scan pays for every probe, but only the later ranked yield is a turn.
pub(super) struct Discovery<'w, W> {
    pub(super) work: &'w mut W,
    pub(super) ranking: bool,
}

impl<W: Observe> Observe for Discovery<'_, W> {
    const CAN_STOP: bool = W::CAN_STOP;

    fn stopped(&mut self) -> bool {
        self.work.stopped()
    }

    fn meter(&mut self) -> Option<&mut Cost> {
        self.work.meter()
    }

    fn ledger(&mut self) -> Option<&mut Ledger> {
        if self.ranking {
            None
        } else {
            self.work.ledger()
        }
    }
}

impl<'a, S, V, DM, IDM> RuntimeNeighborhoodFlatCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn prepare_order<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut ProviderPhase<'a, S, V, DM, IDM>,
        work: &mut Discovery<'_, impl Observe>,
    ) -> Option<()> {
        if self.ordered_candidates.is_some() {
            return Some(());
        }
        let metric = self
            .candidate_metric
            .expect("sorted and probabilistic selectors must retain their compiled metric");
        let mut candidates = Vec::new();
        // The metric can signal cancellation itself. Do not start another
        // pull or publish a partially ranked stream after that callback.
        loop {
            if work.stopped() {
                return None;
            }
            let Some(candidate_id) = self.inner.pull_observed(director, resources, work) else {
                break;
            };
            if work.stopped() {
                return None;
            }
            let candidate = self
                .inner
                .candidate(candidate_id)
                .expect("discovered metric candidate must remain valid");
            let identity = match candidate {
                RuntimeNeighborhoodMove::Scalar(m) if m.opening_id().is_some() => m
                    .resolve_pillar(resources.pillars.get(m.opening_id().unwrap()))
                    .candidate_trace_identity(),
                RuntimeNeighborhoodMove::List(m) => match m.group_id() {
                    Some(id) => Some(m.group_identity(m.group_view(resources.groups.get(id)))),
                    None => candidate.candidate_trace_identity(),
                },
                _ => candidate.candidate_trace_identity(),
            }
            .expect("compiled runtime candidate must expose a logical identity");
            // The enclosing choice pays for the complete scan on first use,
            // including candidates that receive zero probability.
            if let Some(cost) = work.meter() {
                cost.probes += 1;
            }
            let value = metric.measure(director.working_solution(), &identity);
            assert!(
                value.is_finite(),
                "candidate metric `{}` returned a non-finite value",
                metric.name()
            );
            candidates.push((candidate_id, value));
        }

        match self.candidate_order {
            SelectionOrder::Sorted => {}
            SelectionOrder::Probabilistic => {
                let mut rng = StdRng::seed_from_u64(self.candidate_seed);
                let mut weighted = Vec::with_capacity(candidates.len());
                for (candidate_id, weight) in candidates {
                    if work.stopped() {
                        return None;
                    }
                    assert!(
                        weight >= 0.0,
                        "candidate metric `{}` returned a negative probabilistic weight",
                        metric.name()
                    );
                    if weight == 0.0 {
                        assert!(self.inner.release_candidate(candidate_id));
                        continue;
                    }
                    let draw = rng.random::<f64>().max(f64::MIN_POSITIVE);
                    weighted.push((candidate_id, -draw.ln() / weight));
                }
                candidates = weighted;
            }
            SelectionOrder::Original | SelectionOrder::Random | SelectionOrder::Shuffled => {
                unreachable!("only metric-backed candidate orders materialize a stream")
            }
        }
        candidates.sort_by(|(_, left), (_, right)| {
            if let Some(cost) = work.meter() {
                cost.comparisons += 1;
            }
            left.total_cmp(right)
        });
        if work.stopped() {
            return None;
        }
        self.ordered_candidates = Some(
            candidates
                .into_iter()
                .map(|(candidate_id, _)| candidate_id)
                .collect(),
        );
        Some(())
    }
}
