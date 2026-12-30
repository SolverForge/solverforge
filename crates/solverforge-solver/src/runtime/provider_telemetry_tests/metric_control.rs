use super::*;
use crate::builder::context::candidate_metric::{
    RuntimeCandidateMetric, RuntimeCandidateMetricBinding, RuntimeCandidateMetricRegistry,
};
use solverforge_config::{ChangeMoveConfig, MoveThreadCount};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

struct StopMetric {
    owner: std::sync::Weak<Self>,
    calls: AtomicUsize,
    stop_at: usize,
    stop: AtomicBool,
    weight: f64,
}

impl RuntimeCandidateMetric<Shifts> for StopMetric {
    fn measure(&self, _: &Shifts, _: &crate::CandidateTraceIdentity) -> f64 {
        // The host and the original registry entry are the only owners, even mid-scan.
        assert_eq!(self.owner.strong_count(), 2);
        let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if count == self.stop_at {
            self.stop.store(true, Ordering::SeqCst);
        }
        self.weight
    }
}

fn stop_metric(stop_at: usize, weight: f64) -> Arc<StopMetric> {
    Arc::new_cyclic(|owner| StopMetric {
        owner: owner.clone(),
        calls: AtomicUsize::new(0),
        stop_at,
        weight,
        stop: AtomicBool::new(false),
    })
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
    let metric = stop_metric(stop_at, union_weight.unwrap_or(1.0));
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
    assert_eq!(Arc::strong_count(&metric), 2);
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
fn metric_registry_survives_borrowed_and_owned_lowering_without_extra_owners() {
    use crate::heuristic::selector::move_selector::{MoveStreamContext, ResourceMoveCursor};
    use crate::runtime::compiler::{
        compile_runtime_graph, executor::CompiledRuntimePhaseRunner, CompiledRuntimeExecutor,
        RuntimeGraphInput,
    };

    let unused = stop_metric(0, 0.0);
    let cost = stop_metric(0, 1.0);
    let registry = RuntimeCandidateMetricRegistry::new(vec![
        RuntimeCandidateMetricBinding::new("unused", unused.clone()).unwrap(),
        RuntimeCandidateMetricBinding::new("cost", cost.clone()).unwrap(),
    ])
    .unwrap();
    let original = std::ptr::from_ref(registry.get("cost").unwrap());
    let owners = Arc::strong_count(&cost);
    assert_eq!(owners, 2);
    let control = registry.get("cost").unwrap().clone();
    assert_eq!(Arc::strong_count(&cost), owners + 1);
    drop(control);
    let model = RuntimeModel::new(vec![VariableSlot::Scalar(shift_slot())])
        .with_candidate_metrics(registry);
    let context: SearchContext<Shifts, usize, Meter, Meter> =
        SearchContext::new(descriptor(), model, Some(7)).unwrap();
    let (context, extensions) = context.defaults().into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);
    let fixture = || {
        let mut cfg = config();
        let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
            unreachable!()
        };
        phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
            solverforge_config::UnionMoveSelectorConfig {
                selection_order: Some(solverforge_config::UnionSelectionOrder::Sequential),
                selectors: [SelectionOrder::Sorted, SelectionOrder::Probabilistic]
                    .into_iter()
                    .map(|order| {
                        MoveSelectorConfig::ChangeMoveSelector(ChangeMoveConfig {
                            selection_order: Some(order),
                            selection_metric: Some("cost".into()),
                            ..Default::default()
                        })
                    })
                    .collect(),
                ..Default::default()
            },
        ));
        cfg
    };
    let child = compile_runtime_graph(fixture(), &input).unwrap();
    assert_eq!(Arc::strong_count(&cost), owners);
    let mut child =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(child)).unwrap();
    assert!(std::ptr::eq(
        original,
        child
            .source_for_test()
            .providers()
            .candidate_metrics
            .get("cost")
            .unwrap()
    ));
    let mut scope =
        SolverScope::new(ShiftDirector::new(vec![Some(0), Some(0), Some(1)])).with_seed(7);
    scope.start_solving();
    child.solve(&mut scope);
    assert_eq!(scope.stats().step_count(), 1);
    let calls = cost.calls.load(Ordering::SeqCst);
    assert!(calls > 0);
    drop(child);
    let graph = compile_runtime_graph(fixture(), input).unwrap();
    assert_eq!(Arc::strong_count(&cost), owners);
    let runner = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let (mut state, mut resources) = runner.into_first_local_search().unwrap();
    assert!(std::ptr::eq(
        original,
        resources.providers.candidate_metrics.get("cost").unwrap()
    ));
    let mut phase = resources.state.bind(&resources.providers);
    let mut director = ShiftDirector::new(vec![Some(0), Some(0), Some(1)]);
    let mut cursor =
        state.open_cursor_with_resources(&mut phase, &director, MoveStreamContext::default());
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut phase)
        .unwrap();
    assert_eq!(Arc::strong_count(&cost), owners);
    assert!(cost.calls.load(Ordering::SeqCst) > calls);
    assert_eq!(unused.calls.load(Ordering::SeqCst), 0);
    assert!(cursor.release_candidate(first));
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
