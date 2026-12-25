//! Grouped constraints report their matches in constraint analysis: one
//! match per group with a non-zero weight, justified by the group's shifts,
//! for every terminal on a compiler-shared grouped node.

#[path = "grouped_constraint_analysis/mod.rs"]
mod domain;

pub use domain::{define_constraints, Nurse, Roster, Shift};

use solverforge::prelude::*;
use solverforge::ScoreDirector;

fn roster() -> Roster {
    Roster {
        nurses: vec![Nurse { id: 0 }, Nurse { id: 1 }],
        shifts: vec![
            Shift {
                id: 0,
                day: 0,
                nurse_idx: Some(0),
            },
            Shift {
                id: 1,
                day: 0,
                nurse_idx: Some(0),
            },
            Shift {
                id: 2,
                day: 1,
                nurse_idx: Some(1),
            },
        ],
        score: None,
    }
}

#[test]
fn grouped_constraints_justify_their_score_like_the_equivalent_join() {
    let mut director = ScoreDirector::new(roster(), define_constraints());
    assert_eq!(director.calculate_score(), HardSoftScore::of(-2, 3));

    let analyses = director.constraint_analyses();
    assert_eq!(analyses.len(), 3);
    for analysis in &analyses {
        let total = analysis
            .matches
            .iter()
            .fold(HardSoftScore::ZERO, |sum, detailed| sum + detailed.score);
        assert_eq!(total, analysis.score, "{}", analysis.constraint_ref.name);
    }

    let join = &analyses[0];
    let grouped = &analyses[1];
    assert_eq!(join.matches.len(), 1);
    assert_eq!(grouped.score, HardSoftScore::of_hard(-1));
    assert_eq!(grouped.matches.len(), 1, "only nurse 0 costs score");
    let shifts = grouped.matches[0]
        .justification
        .entities
        .iter()
        .map(|entity| entity.display.clone())
        .collect::<Vec<_>>();
    assert_eq!(shifts.len(), 2);
    assert!(shifts
        .iter()
        .all(|shift| shift.contains("nurse_idx: Some(0)")));

    let assigned = &analyses[2];
    assert_eq!(assigned.matches.len(), 2, "both nurses earn a reward");
}
#[test]
fn group_match_is_not_entity_blame() {
    let mut director = ScoreDirector::new(roster(), define_constraints());
    assert_eq!(director.calculate_score(), HardSoftScore::of(-2, 3));
    let mut rows = vec![0, 1];
    assert_eq!(director.penalized_rows(0, None, &mut rows), 0);
    assert!(rows.is_empty());
}
#[test]
fn sequence_penalty_follows_replacement_and_undo_without_entity_blame() {
    use solverforge::stream::{
        collector::{consecutive_runs, Runs},
        ConstraintFactory,
    };
    let grouped = ConstraintFactory::<Roster, HardSoftScore>::new()
        .for_each(Roster::shifts())
        .group_by(
            |s: &Shift| s.nurse_idx,
            consecutive_runs(|s: &Shift| s.day as i64),
        )
        .penalize(|_: &Option<usize>, runs: &Runs| {
            HardSoftScore::of_soft(runs.len().saturating_sub(1) as i64)
        })
        .named("Fragmentation");
    let mut plan = roster();
    plan.shifts[1].day = 2;
    let mut director = ScoreDirector::new(plan, (grouped,));
    director.calculate_score();
    let mut members = Vec::new();
    for (nurse, expected) in [(1, 2), (0, 0), (1, 2)] {
        director.before_variable_changed(0, 2);
        director.working_solution_mut().shifts[2].nurse_idx = Some(nurse);
        director.after_variable_changed(0, 2);
        director.penalized_sequences(1, &mut members);
        assert!(members.is_empty());
        director.penalized_sequences(0, &mut members);
        assert_eq!(members.len(), expected);
        assert_eq!(
            director.constraint_analyses()[0].matches.len(),
            usize::from(expected > 0)
        );
        if expected > 0 {
            let mut keys: Vec<_> = members
                .iter()
                .map(|m| (m.group_start, m.row, m.point))
                .collect();
            keys.sort_unstable();
            assert_eq!(keys, [(0, 0, 0), (0, 1, 2)]);
        }
        let mut rows = vec![2];
        director.penalized_rows(0, None, &mut rows);
        assert!(rows.is_empty());
    }
}
#[test]
fn shared_sequence_guidance_respects_terminal_weights() {
    use solverforge::stream::{
        collector::{consecutive_runs, Runs},
        ConstraintFactory,
    };
    let mut grouped = ConstraintFactory::<Roster, HardSoftScore>::new()
        .for_each(Roster::shifts())
        .group_by(
            |s: &Shift| s.nurse_idx,
            consecutive_runs(|s: &Shift| s.day as i64),
        )
        .penalize(|_: &Option<usize>, runs: &Runs| {
            HardSoftScore::of_soft(runs.len().saturating_sub(1) as i64)
        })
        .named("Fragmentation")
        .reward(|_: &Option<usize>, _: &Runs| HardSoftScore::of_soft(5))
        .named("Coverage");
    let mut plan = roster();
    plan.shifts[1].day = 2;
    for (weights, count) in [([0, 1], 0), ([1, 1], 2), ([1, 0], 2)] {
        grouped.initialize_all_weighted(&plan, &weights);
        let mut members = vec![];
        grouped.append_penalized_sequences_all(0, Some(&weights), &mut members);
        assert_eq!(members.len(), count);
    }
}
