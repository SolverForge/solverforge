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
}

impl RuntimeCandidateMetric<Shifts> for StopMetric {
    fn measure(&self, _: &Shifts, _: &crate::CandidateTraceIdentity) -> f64 {
        let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if count == self.stop_at {
            self.stop.store(true, Ordering::SeqCst);
        }
        1.0
    }
}

fn measure_until(order: SelectionOrder, threads: MoveThreadCount, stop_at: usize) -> usize {
    let metric = Arc::new(StopMetric {
        calls: AtomicUsize::new(0),
        stop_at,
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
    let mut runner = CompiledRuntimeRunner::compile(&cfg, context).unwrap();
    let initial = [Some(0), Some(0), Some(1)];
    let mut scope = SolverScope::new(ShiftDirector::new(initial.to_vec()))
        .with_seed(7)
        .with_terminate(Some(&metric.stop));
    scope.start_solving();
    runner.solve(&mut scope);
    if stop_at != 0 {
        assert_eq!(scope.working_solution().workers, initial);
        assert_eq!(scope.stats().step_count(), 0);
    } else {
        assert_eq!(scope.stats().step_count(), 1);
    }
    metric.calls.load(Ordering::SeqCst)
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
