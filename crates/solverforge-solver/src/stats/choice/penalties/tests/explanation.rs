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
struct Schedule {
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
            jobs: [
                Job { id: 41, flags: 3 },
                Job { id: 12, flags: 0 },
                Job { id: 23, flags: 1 },
            ],
            weights: ConstraintWeights::new(),
            score: None,
        },
        (direct("first", 1), direct("second", 2), gaps),
        SolutionDescriptor::new("Schedule", TypeId::of::<Schedule>()),
        |s, _| s.jobs.len(),
    );
    let mut index = Penalties::default();
    let mut generation = NonZeroU64::MIN;
    // One of two matches disappears, then the last one. The untouched job
    // must survive both partial refreshes before its own retraction.
    #[derive(Debug)]
    enum Change {
        Initial,
        Edit(usize, u8),
        Replace,
        Disable(&'static str),
    }
    use Change::*;
    for (change, expected, count) in [
        (Initial, 6, 2),
        (Edit(0, 2), 2, 2),
        (Edit(0, 0), 2, 1),
        (Edit(2, 0), 2, 0),
        (Replace, 6, 2),
        (Disable("first"), 3, 1),
        (Disable("second"), 0, 0),
    ] {
        match change {
            Initial => {}
            Edit(row, flags) => {
                index.commit(Some(generation), |p| p.changed(0, row, true));
                director.before_variable_changed(0, row);
                director.working_solution_mut().jobs[row].flags = flags;
                director.after_variable_changed(0, row);
                assert!(index.active(0).is_none());
            }
            Replace => {
                director.working_solution_mut().jobs = [
                    Job { id: 12, flags: 0 },
                    Job { id: 41, flags: 1 },
                    Job { id: 23, flags: 2 },
                ];
                director.reset();
            }
            Disable(name) => {
                director.working_solution_mut().weights.set(name, 0);
                director.reset();
            }
        }
        if !matches!(change, Initial) {
            generation = generation.checked_add(1).unwrap();
        }
        director.calculate_score();
        let visits = index.refresh(generation, 0, |d, subset, rows| {
            director.penalized_rows(d, subset, rows)
        });
        assert_eq!(visits, expected, "{change:?}");

        let analyses = director.constraint_analyses();
        let jobs = &director.working_solution().jobs;
        let mut explained = FastSet::default();
        for analysis in &analyses[..2] {
            for m in &analysis.matches {
                if m.score < SoftScore::of(0) {
                    let [entity] = m.justification.entities.as_slice() else {
                        panic!("expected one job per direct match");
                    };
                    let id = entity
                        .planning_id
                        .as_ref()
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    explained.insert(jobs.iter().position(|job| job.id == id).unwrap());
                }
            }
        }
        // Every job belongs to a penalized sequence, even with both direct
        // constraints disabled. Those members must not enter the row index.
        assert_eq!(analyses[2].score, SoftScore::of(-1));
        let mut members = Vec::new();
        director.penalized_sequences(0, &mut members);
        assert_eq!(members.len(), jobs.len());
        assert_eq!(explained.len(), count);
        assert_eq!(
            index.active(0),
            (expected != 0).then_some(&explained),
            "{change:?}"
        );
    }
}
