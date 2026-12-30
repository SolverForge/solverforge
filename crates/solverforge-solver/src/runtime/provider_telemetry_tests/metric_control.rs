use super::*;
use crate::builder::context::candidate_metric::{
    RuntimeCandidateMetric, RuntimeCandidateMetricBinding, RuntimeCandidateMetricRegistry,
};
use solverforge_config::{ChangeMoveConfig, MoveThreadCount};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

struct StopMetric {
    calls: AtomicUsize,
    stop_at: usize,
    stop: AtomicBool,
    weight: f64,
}

impl RuntimeCandidateMetric<Shifts> for StopMetric {
    fn measure(&self, _: &Shifts, _: &crate::CandidateTraceIdentity) -> f64 {
        let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if count == self.stop_at {
            self.stop.store(true, Ordering::SeqCst);
        }
        self.weight
    }
}

fn measure_until(order: SelectionOrder, threads: MoveThreadCount, stop_at: usize) -> usize {
    measure(order, threads, stop_at, None)
}

fn measure(
    order: SelectionOrder,
    threads: MoveThreadCount,
    stop_at: usize,
    union_weight: Option<f64>,
) -> usize {
    let metric = Arc::new(StopMetric {
        calls: AtomicUsize::new(0),
        stop_at,
        weight: union_weight.unwrap_or(1.0),
        stop: AtomicBool::new(false),
    });
    let binding = RuntimeCandidateMetricBinding::new("cost", metric.clone()).unwrap();
    let model = RuntimeModel::new(vec![VariableSlot::Scalar(shift_slot())])
        .with_candidate_metrics(RuntimeCandidateMetricRegistry::new(vec![binding]).unwrap());
    let context: SearchContext<Shifts, usize, Meter, Meter> =
        SearchContext::new(descriptor(), model, Some(7)).unwrap();
    let mut cfg = config();
    cfg.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.move_selector = Some(MoveSelectorConfig::ChangeMoveSelector(ChangeMoveConfig {
        selection_order: Some(order),
        selection_metric: Some("cost".into()),
        ..Default::default()
    }));
    if union_weight.is_some() {
        let ranked = phase.move_selector.take().unwrap();
        phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
            solverforge_config::UnionMoveSelectorConfig {
                selection_order: Some(solverforge_config::UnionSelectionOrder::Sequential),
                selectors: vec![
                    ranked,
                    MoveSelectorConfig::ChangeMoveSelector(Default::default()),
                ],
                ..Default::default()
            },
        ));
    }
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let initial = [Some(0), Some(0), Some(1)];
    let mut scope = SolverScope::new(ShiftDirector::new(initial.to_vec()))
        .with_seed(7)
        .with_terminate(Some(&metric.stop));
    if union_weight.is_some() {
        enable_work_trace(&mut scope);
    }
    scope.start_solving();
    runner.solve(&mut scope);
    if stop_at != 0 {
        assert_eq!(scope.working_solution().workers, initial);
        assert_eq!(scope.stats().step_count(), 0);
    } else {
        assert_eq!(scope.stats().step_count(), 1);
    }
    let calls = metric.calls.load(Ordering::SeqCst);
    if let Some(weight) = union_weight {
        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        let lanes = &trace.choices[0].nodes[2];
        // Each row reads its domain, three values and the current assignment.
        // Only the ranked lane also measures each value and the unassigned edit.
        let values = scope.working_solution().candidates.len();
        let generation = (initial.len() * (values + 2)) as u128;
        assert_eq!(calls, initial.len() * (values + 1));
        assert_eq!(lanes[0].work.probes, generation + calls as u128);
        assert_eq!(lanes[0].work.comparisons > 0, weight > 0.0);
        assert_eq!(
            lanes[0].attempts,
            if weight == 0.0 { 1 } else { calls as u64 + 1 }
        );
        assert_eq!(lanes[1].work.probes, generation);
        assert_eq!(lanes[1].work.comparisons, 0);
    }
    calls
}

#[test]
fn metric_scan_stops_before_the_next_host_callback() {
    for order in [SelectionOrder::Sorted, SelectionOrder::Probabilistic] {
        for threads in [
            MoveThreadCount::None,
            MoveThreadCount::Count(2.try_into().unwrap()),
        ] {
            let count = measure_until(order, threads.clone(), 0);
            assert!(count > 1);
            for stop in 1..=count {
                assert_eq!(measure_until(order, threads.clone(), stop), stop);
            }
        }
    }
}

#[test]
fn metric_setup_is_paid_once_even_when_all_candidates_are_filtered() {
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        for (order, weight) in [
            (SelectionOrder::Sorted, 1.0),
            (SelectionOrder::Probabilistic, 1.0),
            (SelectionOrder::Probabilistic, 0.0),
        ] {
            measure(order, threads.clone(), 0, Some(weight));
        }
    }
}
