use super::*;
use crate::CandidateTraceDisposition::{Applied, DiscardedSpeculative, Evaluated, Selected};
use crate::CandidateTraceIdentity::{Composite, Operation};
use crate::{CandidatePullTelemetry, CandidateTraceCoordinate::Unsigned, CandidateTraceTelemetry};

fn edit(row: usize, value: usize) -> RepairCandidate<Shifts> {
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    RepairCandidate::new("transfer", vec![worker.set(row, Some(value))])
}

fn run(
    policy: SearchPolicy,
    threads: MoveThreadCount,
) -> (CandidateTraceTelemetry, Vec<Option<usize>>) {
    let mut cfg = change_pair(7);
    cfg.search_policy = Some(policy);
    cfg.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    let Some(MoveSelectorConfig::UnionMoveSelector(union)) = &mut phase.move_selector else {
        unreachable!()
    };
    union.selectors = vec![branch("advance"), branch("alternative")];
    // Two losses then a gain consume a complete 2:1 cycle, so even the
    // static scheduler that restarts each step has the same six-step prefix.
    let context = with_repairs(vec![
        ConflictRepair::new("advance", |plan, _| {
            let row = plan.workers.iter().position(|&w| w == Some(0)).unwrap();
            vec![edit(40, 0), edit(row, 1)]
        }),
        ConflictRepair::new("alternative", |plan, _| {
            vec![if plan.workers[5] == Some(1) {
                edit(7, 2)
            } else {
                edit(41, 0)
            }]
        }),
    ]);
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let mut workers = vec![Some(0); 42];
    workers[40..].fill(Some(1));
    let mut scope = SolverScope::new(ShiftDirector::new(workers)).with_seed(7);
    enable_trace(&mut scope, 64);
    scope.start_solving();
    runner.solve(&mut scope);
    runner.on_solver_terminal(&mut scope);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    assert!(!trace.truncated);
    (trace, scope.best_solution().unwrap().workers.clone())
}

fn evaluations(trace: &CandidateTraceTelemetry) -> Vec<&CandidatePullTelemetry> {
    trace
        .pulls
        .iter()
        .filter(|p| !p.dispositions.contains(&DiscardedSpeculative))
        .inspect(|p| assert!(p.dispositions.contains(&Evaluated)))
        .collect()
}

#[test]
fn reported_choice_matches_committed_move() {
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let (live, learned) = run(SearchPolicy::Adaptive, threads.clone());
        let (control, fixed) = run(SearchPolicy::Static, threads);
        let root = |r: &crate::SearchChoiceOutcome| r.search == 0 && r.node == 2;
        let edge = live
            .search_choices()
            .filter(root)
            .find(|r| r.redirect.is_some())
            .unwrap();
        let event = edge.redirect.unwrap();
        assert_eq!((event.updated_after, event.attempt), (18, 20));
        assert_eq!((edge.lane, event.previous_lane), (0, 1));
        assert_eq!(event.before, (2, 3));
        assert_eq!(edge.final_share, Some(event.after));
        assert!(u128::from(event.after.0) * 4 > event.after.1 * 3);
        assert!(control
            .search_choices()
            .filter(root)
            .all(|r| r.redirect.is_none() && r.final_share.is_none()));

        let actual = evaluations(&live);
        let baseline = evaluations(&control);
        let at = event.attempt as usize - 1;
        assert_eq!((actual.len(), baseline.len()), (at + 1, at + 1));
        // Global pull ordinals include discarded speculative candidates.
        for (a, b) in actual[..at].iter().zip(&baseline) {
            assert_eq!(
                (a.step_index, a.selector_index),
                (b.step_index, b.selector_index)
            );
            assert_eq!(a.identity, b.identity);
            assert_eq!(a.dispositions, b.dispositions);
        }
        assert_eq!(&learned[6..8], &[Some(1), Some(0)]);
        assert_eq!(&fixed[6..8], &[Some(0), Some(2)]);
        for (trace, pulls, lane, row, value, workers) in [
            (&live, actual, edge.lane, 6, 1, learned),
            (&control, baseline, event.previous_lane, 7, 2, fixed),
        ] {
            let winner = pulls[at];
            assert_eq!(winner.step_index, 6);
            assert_eq!(winner.selector_index, Some(lane));
            assert_eq!(winner.dispositions, [Evaluated, Selected, Applied]);
            let Some(Composite(repair)) = &winner.identity else {
                panic!("expected a provider repair")
            };
            let [Operation(change)] = repair.children.as_slice() else {
                panic!("expected one scalar edit")
            };
            assert_eq!(change.components, [Unsigned(row), Unsigned(value)]);
            assert_eq!(&workers[..6], &[Some(1); 6]);
            assert_eq!(workers[row as usize], Some(value as usize));
            let rows: Vec<_> = trace.search_choices().filter(root).collect();
            assert_eq!(rows.len(), 2);
            for choice in rows {
                let mut evaluated = 0;
                let mut applied = 0;
                for pull in pulls
                    .iter()
                    .filter(|p| p.selector_index == Some(choice.lane))
                {
                    evaluated += 1;
                    applied += u64::from(pull.dispositions.contains(&Applied));
                }
                assert_eq!(choice.evaluated, evaluated);
                assert_eq!(choice.attempts, evaluated);
                assert_eq!(choice.commits, applied);
                assert_eq!(choice.new_bests, choice.commits);
            }
        }
    }
}
