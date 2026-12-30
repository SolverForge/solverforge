use super::*;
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
        resources: &mut ProviderExecutionResources<S>,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<()> {
        if self.ordered_candidates.is_some() {
            return Some(());
        }
        let metric = self
            .candidate_metric
            .as_ref()
            .expect("sorted and probabilistic selectors must retain their compiled metric");
        let mut candidates = Vec::new();
        // The metric can signal cancellation itself. Do not start another
        // pull or publish a partially ranked stream after that callback.
        loop {
            if work.stopped() {
                return None;
            }
            let Some(candidate_id) = self.inner.pull_observed(
                director,
                resources,
                &mut crate::stats::choice::ControlOnly(work),
            ) else {
                break;
            };
            if work.stopped() {
                return None;
            }
            let candidate = self
                .inner
                .candidate(candidate_id)
                .expect("discovered metric candidate must remain valid");
            let identity = candidate
                .candidate_trace_identity()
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
