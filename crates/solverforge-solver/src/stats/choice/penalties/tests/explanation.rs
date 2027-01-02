//! Compare the committed row index with full, planning-id-based explanations.
use super::*;
use solverforge_core::{domain::SolutionDescriptor, ConstraintWeights};
use solverforge_scoring::stream::{
    collection_extract::{model_source, AnalysisPlanningId},
    collector::{consecutive_runs, Runs},
    ConstraintFactory,
};
use solverforge_scoring::WeightedMode;
use std::any::TypeId;

#[derive(Clone, Debug)]
struct Job {
    id: usize,
    flags: u8,
}

impl AnalysisPlanningId for Job {
    fn analysis_planning_id(&self) -> Option<String> {
        Some(self.id.to_string())
    }
}

#[derive(Clone, Debug)]
struct Worker {
    id: usize,
    unavailable: bool,
}

impl AnalysisPlanningId for Worker {
    fn analysis_planning_id(&self) -> Option<String> {
        Some(self.id.to_string())
    }
}

#[derive(Clone, Debug)]
struct Schedule {
    workers: [Worker; 2],
    jobs: [Job; 3],
    weights: ConstraintWeights,
    score: Option<SoftScore>,
}

impl PlanningSolution for Schedule {
    type Score = SoftScore;
    const HAS_CONSTRAINT_WEIGHTS: bool = true;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }

    fn constraint_weights(&self) -> Option<&ConstraintWeights> {
        Some(&self.weights)
    }
}

#[test]
fn committed_rows_match_explanations_across_retractions_replacement_and_disable() {
    let jobs = || {
        model_source(
            (|s: &Schedule| s.jobs.as_slice()) as fn(&Schedule) -> &[Job],
            ChangeSource::Descriptor(0),
        )
    };
    let direct = |name: &'static str, mask: u8| {
        IncrementalUniConstraint::new(
            ConstraintRef::new("", name),
            ImpactType::Penalty,
            jobs(),
            move |_: &Schedule, job: &Job| job.flags & mask != 0,
            |_: &Job| SoftScore::of(1),
            false,
        )
    };
    let unavailable = IncrementalUniConstraint::new(
        ConstraintRef::new("", "unavailable"),
        ImpactType::Penalty,
        model_source(
            (|s: &Schedule| s.workers.as_slice()) as fn(&Schedule) -> &[Worker],
            ChangeSource::Descriptor(1),
        ),
        |_: &Schedule, worker: &Worker| worker.unavailable,
        |_: &Worker| SoftScore::of(1),
        false,
    );
    let gaps = ConstraintFactory::<Schedule, SoftScore>::new()
        .for_each(jobs())
        .group_by(
            |_: &Job| 7usize,
            consecutive_runs(|job: &Job| job.id as i64),
        )
        .penalize(|_: &usize, runs: &Runs| SoftScore::of(i64::from(runs.len() > 1)))
        .named("gaps");
    let mut director = ScoreDirector::<Schedule, _, _, WeightedMode>::with_descriptor_in_mode(
        Schedule {
            workers: [
                Worker {
                    id: 41,
                    unavailable: true,
                },
                Worker {
                    id: 12,
                    unavailable: false,
                },
            ],
            jobs: [
                Job { id: 41, flags: 3 },
                Job { id: 12, flags: 0 },
                Job { id: 23, flags: 1 },
            ],
            weights: ConstraintWeights::new(),
            score: None,
        },
        (direct("first", 1), direct("second", 2), unavailable, gaps),
        SolutionDescriptor::new("Schedule", TypeId::of::<Schedule>()),
        |s, d| match d {
            0 => s.jobs.len(),
            1 => s.workers.len(),
            _ => unreachable!(),
        },
    );
    let mut index = Penalties::default();
    let mut generation = NonZeroU64::MIN;
    // One of two matches disappears, then the last one. The untouched job
    // must survive both partial refreshes before its own retraction.
    #[derive(Debug)]
    enum Change {
        Initial,
        Edit(usize, u8),
        EditBeforeRescore(usize, u8),
        Replace,
        UndoWorkerTrial,
        CommitWorker,
        Disable(&'static str),
    }
    use Change::*;
    for (change, expected, count) in [
        (Initial, [6, 2], [2, 1]),
        (Edit(0, 2), [2, 0], [2, 1]),
        (Edit(0, 0), [2, 0], [1, 1]),
        (Edit(2, 0), [2, 0], [0, 1]),
        (Edit(1, 2), [2, 0], [1, 1]),
        (EditBeforeRescore(0, 1), [6, 0], [2, 1]),
        (Replace, [6, 2], [2, 1]),
        (UndoWorkerTrial, [0, 0], [2, 1]),
        (CommitWorker, [0, 1], [2, 0]),
        (Disable("first"), [3, 2], [1, 0]),
        (Disable("second"), [0, 2], [0, 0]),
    ] {
        match change {
            Initial => {}
            Edit(row, flags) | EditBeforeRescore(row, flags) => {
                index.commit(Some(generation), |p| p.changed(0, row, true));
                director.before_variable_changed(0, row);
                director.working_solution_mut().jobs[row].flags = flags;
                director.after_variable_changed(0, row);
                assert!(index.active(0).is_none());
                if matches!(change, EditBeforeRescore(..)) {
                    // The director cannot attribute rows between reset and scoring.
                    // An unsupported subset must not expose the old row 1 alone.
                    director.reset();
                    let visits =
                        index.refresh(generation.checked_add(1).unwrap(), 0, |d, subset, rows| {
                            assert_eq!(subset.unwrap(), [row]);
                            director.penalized_rows(d, subset, rows)
                        });
                    assert_eq!(visits, 0);
                    assert!(index.active(0).is_none());
                }
            }
            Replace => {
                director.working_solution_mut().jobs = [
                    Job { id: 12, flags: 0 },
                    Job { id: 41, flags: 1 },
                    Job { id: 23, flags: 2 },
                ];
                director.working_solution_mut().workers.swap(0, 1);
                director.reset();
            }
            UndoWorkerTrial | CommitWorker => {
                // Both types now have planning id 41 at local row 1.
                let state = director.snapshot_score_state();
                if matches!(change, CommitWorker) {
                    index.commit(Some(generation), |p| p.changed(1, 1, true));
                    assert!(index.active(1).is_none());
                }
                assert!(index.active(0).unwrap().contains(&1));
                director.before_variable_changed(1, 1);
                director.working_solution_mut().workers[1].unavailable = false;
                director.after_variable_changed(1, 1);
                assert_eq!(director.calculate_score(), SoftScore::of(-3));
                if matches!(change, UndoWorkerTrial) {
                    assert!(index.active(1).unwrap().contains(&1));
                    director.before_variable_changed(1, 1);
                    director.working_solution_mut().workers[1].unavailable = true;
                    director.after_variable_changed(1, 1);
                    assert_eq!(director.calculate_score(), SoftScore::of(-4));
                    director.restore_score_state(state);
                }
            }
            Disable(name) => {
                director.working_solution_mut().weights.set(name, 0);
                director.reset();
            }
        }
        if !matches!(change, Initial | UndoWorkerTrial) {
            generation = generation.checked_add(1).unwrap();
        }
        director.calculate_score();
        for descriptor in [0, 1] {
            let visits = index.refresh(generation, descriptor, |d, subset, rows| {
                director.penalized_rows(d, subset, rows)
            });
            assert_eq!(visits, expected[descriptor], "{change:?}: {descriptor}");
        }

        let analyses = director.constraint_analyses();
        let jobs = &director.working_solution().jobs;
        let workers = &director.working_solution().workers;
        let mut explained = [FastSet::default(), FastSet::default()];
        for analysis in &analyses[..3] {
            for m in &analysis.matches {
                if m.score < SoftScore::of(0) {
                    let [entity] = m.justification.entities.as_slice() else {
                        panic!("expected one entity per direct match");
                    };
                    let id = entity
                        .planning_id
                        .as_ref()
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    let (descriptor, row) = match entity.short_type_name() {
                        "Job" => (0, jobs.iter().position(|job| job.id == id)),
                        "Worker" => (1, workers.iter().position(|worker| worker.id == id)),
                        other => panic!("unexpected contributor: {other}"),
                    };
                    explained[descriptor].insert(row.unwrap());
                }
            }
        }
        // Every job belongs to a penalized sequence, even with both direct
        // constraints disabled. Those members must not enter the row index.
        assert_eq!(analyses[3].score, SoftScore::of(-1));
        let mut members = Vec::new();
        director.penalized_sequences(0, &mut members);
        assert_eq!(members.len(), jobs.len());
        for descriptor in [0, 1] {
            assert_eq!(explained[descriptor].len(), count[descriptor], "{change:?}");
            let disabled = descriptor == 0 && matches!(change, Disable("second"));
            assert_eq!(
                index.active(descriptor),
                (!disabled).then_some(&explained[descriptor]),
                "{change:?}: {descriptor}"
            );
        }
    }
}
