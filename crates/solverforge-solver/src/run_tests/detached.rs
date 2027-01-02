use super::*;
use crate::run::ChannelProgressCallback;

#[test]
fn detached_channel_skips_progress_before_snapshot_but_custom_callback_still_runs() {
    let runtime = SolverRuntime::detached();
    let director = ScoreDirector::with_descriptor(
        TestSolution { score: None },
        ScoreFromSolutionConstraints,
        SolutionDescriptor::new("TestSolution", TypeId::of::<TestSolution>()),
        |_, _| 1,
    );
    let scope = SolverScope::new_with_callback(
        director,
        ChannelProgressCallback::new(runtime),
        None,
        Some(runtime),
    );
    assert!(!scope.publishes_progress());
    scope.report_progress();
    scope.report_best_solution();

    let calls = AtomicUsize::new(0);
    let scope =
        scope.with_progress_callback(|_: crate::scope::SolverProgressRef<'_, TestSolution>| {
            calls.fetch_add(1, Ordering::Relaxed);
        });
    assert!(scope.publishes_progress());
    scope.report_progress();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}
