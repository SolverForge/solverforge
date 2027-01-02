use super::*;

#[test]
fn partitioner_reads_the_working_solution_in_place() {
    for workers in [1, 2] {
        let solution = PartitionedLifecycleSolution {
            value: 3,
            shadow: 30,
            score: None,
        };
        let mut solver_scope = SolverScope::new(PartitionedLifecycleDirector::new(solution));
        solver_scope.initialize_working_solution_as_best();
        let working = std::ptr::from_ref(solver_scope.working_solution()) as usize;

        let partitioned = AtomicUsize::new(0);
        let merged = AtomicUsize::new(0);
        let partitioner = FunctionalPartitioner::new(
            |solution: &PartitionedLifecycleSolution| {
                partitioned.store(std::ptr::from_ref(solution) as usize, Ordering::SeqCst);
                [1, 2]
                    .map(|value| PartitionedLifecycleSolution {
                        value,
                        shadow: 0,
                        score: None,
                    })
                    .into()
            },
            |original: &PartitionedLifecycleSolution,
             partitions: Vec<PartitionedLifecycleSolution>| {
                merged.store(std::ptr::from_ref(original) as usize, Ordering::SeqCst);
                assert_eq!(original.value, 3, "the original is unchanged at the merge");
                let values: Vec<_> = partitions.iter().map(|part| part.value).collect();
                assert_eq!(values, [1, 2], "partitions keep their order");
                PartitionedLifecycleSolution {
                    value: 12,
                    shadow: 0,
                    score: None,
                }
            },
        );
        let config = PartitionedSearchConfig {
            thread_count: ThreadCount::Specific(std::num::NonZeroUsize::new(workers).unwrap()),
            log_progress: false,
        };
        let mut phase = PartitionedSearchPhase::with_config(
            partitioner,
            PartitionedLifecycleDirector::new,
            || {
                (CountStepsPhase {
                    attempts: Arc::new(AtomicUsize::new(0)),
                    max_steps: 1,
                },)
            },
            config,
        );

        phase.solve(&mut solver_scope);
        drop(phase);

        assert_eq!(partitioned.into_inner(), working);
        assert_eq!(merged.into_inner(), working);
        assert_eq!(solver_scope.working_solution().value, 12);
    }
}
