use super::support::*;
use crate::stream::collector::{consecutive_runs, indexed_presence, IndexedPresence, Runs};
use crate::SequenceMember;

fn plan(extra: usize) -> Plan {
    let mut work = vec![
        Work {
            bucket: 0,
            demand: 5,
            enabled: true,
        },
        Work {
            bucket: 0,
            demand: 9,
            enabled: true,
        },
    ];
    work.extend((1..=extra).map(|bucket| Work {
        bucket,
        demand: 0,
        enabled: true,
    }));
    Plan {
        work,
        capacity: Vec::new(),
    }
}

fn member(group_start: usize, row: usize, point: i64) -> SequenceMember {
    SequenceMember {
        group_start,
        row,
        point,
    }
}

fn check_locality(mut constraint: impl IncrementalConstraint<Plan, SoftScore>, extra: usize) {
    let mut plan = plan(extra);
    let mut total = constraint.initialize(&plan);
    let mut members = Vec::new();
    for (point, visits) in [(9, 3), (6, 0), (9, 3)] {
        if plan.work[1].demand != point {
            total = total + constraint.on_retract(&plan, 1, 0);
            assert_eq!(constraint.append_penalized_sequences(0, &mut members), 0);
            plan.work[1].demand = point;
            total = total + constraint.on_insert(&plan, 1, 0);
        }
        assert_eq!(total, constraint.evaluate(&plan));
        assert_eq!(
            constraint.append_penalized_sequences(0, &mut members),
            visits
        );
        let mut blamed = Vec::new();
        constraint.append_penalized_rows(&plan, 0, None, &mut blamed);
        assert!(blamed.is_empty());
        let matches = constraint.get_matches(&plan);
        if point == 9 {
            assert_eq!(members, [member(0, 0, 5), member(0, 1, 9)]);
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].score, SoftScore::of(-1));
            assert_eq!(matches[0].justification.entities.len(), members.len());
            for (entity, member) in matches[0].justification.entities.iter().zip(&members) {
                assert_eq!(entity.display, format!("{:?}", plan.work[member.row]));
            }
        } else {
            assert!(members.is_empty());
            assert!(matches.is_empty());
        }
        members.clear();
        constraint.append_penalized_sequences(1, &mut members);
        assert!(members.is_empty());
    }
    constraint.reset();
    assert_eq!(constraint.append_penalized_sequences(0, &mut members), 0);
}

#[test]
fn group_match_is_not_entity_blame_and_trial_never_leaks_guidance() {
    for extra in [0, 256] {
        let stream = || {
            ConstraintFactory::<Plan, SoftScore>::new().for_each(source(
                work as fn(&Plan) -> &[Work],
                ChangeSource::Descriptor(0),
            ))
        };
        let direct = stream()
            .group_by(|w: &Work| w.bucket, consecutive_runs(|w: &Work| w.demand))
            .penalize(|_: &usize, runs: &Runs| SoftScore::of(i64::from(runs.len() > 1)))
            .named("gaps");
        check_locality(direct, extra);
        let projected = stream()
            .project(MoveOnlyWorkEntryProjection)
            .group_by(
                |e: &MoveOnlyEntry| e.bucket,
                indexed_presence(|e: &MoveOnlyEntry| e.delta),
            )
            .penalize(|_: &usize, points: &IndexedPresence| {
                SoftScore::of(i64::from(points.runs().len() > 1))
            })
            .named("projected gaps");
        check_locality(projected, extra);
    }
}

#[test]
fn explicit_shared_builder_preserves_operator_sequence_membership() {
    use crate::constraint::relational::{GroupAdapter, SharedOperatorBuilder};
    use crate::stream::relational::{
        leaf_collector::{leaf_key, LeafCollector},
        operator::{CollectionNode, GroupNode},
    };
    use solverforge_core::ImpactType;

    let node = GroupNode::new(
        CollectionNode::new(
            source(work as fn(&Plan) -> &[Work], ChangeSource::Descriptor(0)),
            0,
        ),
        leaf_key(|w: &Work| w.bucket),
        LeafCollector::new(consecutive_runs(|w: &Work| w.demand)),
    );
    let mut constraint = SharedOperatorBuilder::first_with_hard(
        node,
        GroupAdapter::new(),
        ImpactType::Penalty,
        |_: &usize, runs: &Runs| SoftScore::of(i64::from(runs.len() > 1)),
        false,
    )
    .first_named("gaps")
    .reward(|_: &usize, _: &Runs| SoftScore::of(1))
    .named("bonus");
    let plan = plan(1);
    let mut members = Vec::new();
    constraint.initialize_all_weighted(&plan, &[0, 1]);
    constraint.on_retract_all_weighted(&plan, 1, 0, &[0, 1]);
    constraint.on_insert_all_weighted(&plan, 1, 0, &[0, 1]);
    constraint.append_penalized_sequences_all(0, Some(&[0, 1]), &mut members);
    assert!(members.is_empty());
    constraint.append_penalized_sequences_all(0, Some(&[1, 1]), &mut members);
    assert_eq!(members, [member(0, 0, 5), member(0, 1, 9)]);
}

#[test]
fn shared_slots_reweight_without_repeating_members_and_follow_dense_order() {
    let mut constraint = ConstraintFactory::<Plan, SoftScore>::new()
        .for_each(source(
            work as fn(&Plan) -> &[Work],
            ChangeSource::Descriptor(0),
        ))
        .group_by(|w: &Work| w.bucket, consecutive_runs(|w: &Work| w.demand))
        .penalize(|k: &usize, _: &Runs| SoftScore::of(if *k == 0 { 1 } else { -1 }))
        .named("first")
        .penalize(|k: &usize, _: &Runs| SoftScore::of(i64::from(*k != 1)))
        .named("overlap")
        .reward(|_: &usize, _: &Runs| SoftScore::of(4))
        .named("reward");
    let plan = plan(2);
    let slots = [2, 3, 1];
    constraint.initialize_all_weighted(&plan, &slots);
    let check = |c: &_, weights: &[u32], visits, expected: &[SequenceMember]| {
        let mut members = Vec::new();
        assert_eq!(
            ConstraintSet::<Plan, SoftScore>::append_penalized_sequences_all(
                c,
                0,
                Some(weights),
                &mut members
            ),
            visits
        );
        assert_eq!(members, expected);
    };
    check(&constraint, &[0, 0, 1], 0, &[]);
    check(
        &constraint,
        &[1, 0, 0],
        3,
        &[member(0, 0, 5), member(0, 1, 9)],
    );
    check(
        &constraint,
        &slots,
        5,
        &[member(0, 0, 5), member(0, 1, 9), member(2, 3, 0)],
    );
    constraint.on_retract_all_weighted(&plan, 1, 0, &slots);
    check(&constraint, &slots, 4, &[member(0, 3, 0), member(1, 0, 5)]);
    constraint.on_insert_all_weighted(&plan, 1, 0, &slots);
    check(
        &constraint,
        &slots,
        5,
        &[member(0, 3, 0), member(1, 0, 5), member(1, 1, 9)],
    );
    constraint.on_retract_all_weighted(&plan, 3, 0, &slots);
    check(&constraint, &slots, 3, &[member(0, 0, 5), member(0, 1, 9)]);
    constraint.reset_all();
    check(&constraint, &slots, 0, &[]);
}

#[test]
fn signed_reward_tracks_the_last_active_output_through_reuse() {
    let mut constraint = ConstraintFactory::<Plan, SoftScore>::new()
        .for_each(source(
            work as fn(&Plan) -> &[Work],
            ChangeSource::Descriptor(0),
        ))
        .group_by(|w: &Work| w.bucket, consecutive_runs(|w: &Work| w.demand))
        .reward(|k: &usize, _: &Runs| SoftScore::of(if *k == 1 { -1 } else { 1 }))
        .named("signed");
    let mut plan = plan(1);
    let mut members = Vec::new();
    constraint.initialize(&plan);
    for bucket in [2, 1] {
        assert_eq!(
            constraint.append_penalized_sequences_all(0, Some(&[0]), &mut members),
            0
        );
        constraint.on_retract(&plan, 2, 0);
        assert_eq!(constraint.append_penalized_sequences(0, &mut members), 0);
        plan.work[2].bucket = bucket;
        constraint.on_insert(&plan, 2, 0);
        let visits = constraint.append_penalized_sequences_all(0, Some(&[3]), &mut members);
        if bucket == 1 {
            assert_eq!(visits, 2);
            assert_eq!(members, [member(0, 2, 0)]);
        } else {
            assert_eq!(visits, 0);
            assert!(members.is_empty());
        }
    }
}

#[test]
fn director_reads_only_active_groups_after_replacement_and_undo() {
    let penalty = ConstraintFactory::<Plan, SoftScore>::new()
        .for_each(source(
            work as fn(&Plan) -> &[Work],
            ChangeSource::Descriptor(0),
        ))
        .group_by(|w: &Work| w.bucket, consecutive_runs(|w: &Work| w.demand))
        .penalize(|_: &usize, runs: &Runs| SoftScore::of(i64::from(runs.len() > 1)))
        .named("gaps");
    let mut director = ScoreDirector::new(plan(256), (penalty,));
    let mut members = Vec::new();
    assert_eq!(director.penalized_sequences(0, &mut members), 0);
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    assert_eq!(director.penalized_sequences(0, &mut members), 3);
    assert_eq!(members, [member(0, 0, 5), member(0, 1, 9)]);
    for (point, visits) in [(6, 0), (9, 3)] {
        director.before_variable_changed(0, 1);
        director.working_solution_mut().work[1].demand = point;
        director.after_variable_changed(0, 1);
        assert_eq!(director.penalized_sequences(0, &mut members), visits);
        if visits == 0 {
            assert!(members.is_empty());
        } else {
            assert_eq!(members, [member(0, 0, 5), member(0, 1, 9)]);
        }
    }
}

#[test]
fn fact_change_rekeys_committed_contributors_without_reassignment() {
    use solverforge_core::domain::PlanningSolution;

    #[derive(Clone)]
    struct Schedule {
        delayed_line: usize,
        jobs: [Work; 4],
    }
    impl PlanningSolution for Schedule {
        type Score = SoftScore;
        fn score(&self) -> Option<SoftScore> {
            None
        }
        fn set_score(&mut self, _: Option<SoftScore>) {}
        fn update_all_shadows(&mut self) {
            for job in &mut self.jobs[2..] {
                job.demand = if job.bucket == self.delayed_line {
                    9
                } else {
                    6
                };
            }
        }
    }
    let stream = || {
        ConstraintFactory::<Schedule, SoftScore>::new().for_each(source(
            (|s: &Schedule| s.jobs.as_slice()) as fn(&Schedule) -> &[Work],
            ChangeSource::Descriptor(0),
        ))
    };
    let late = stream()
        .filter(|job: &Work| job.demand > 6)
        .penalize(SoftScore::of(1))
        .named("late job");
    let gaps = stream()
        .project(MoveOnlyWorkEntryProjection)
        .group_by(
            |e: &MoveOnlyEntry| e.bucket,
            indexed_presence(|e: &MoveOnlyEntry| e.delta),
        )
        .penalize(|_: &usize, points: &IndexedPresence| {
            SoftScore::of(i64::from(points.runs().len() > 1))
        })
        .named("line gap");
    let schedule = Schedule {
        delayed_line: 0,
        jobs: [0, 1, 0, 1].map(|bucket| Work {
            bucket,
            demand: 5,
            enabled: true,
        }),
    };
    let mut director = ScoreDirector::new(schedule, (late, gaps));
    let mut rows = Vec::new();
    let mut members = Vec::new();
    // Same assignments, row count and score. Only the fact and its derived
    // coordinates change. A group handle is not either source row.
    for line in [0, 1, 0] {
        director.working_solution_mut().delayed_line = line;
        director.reset();
        assert_eq!(director.penalized_rows(0, None, &mut rows), 0);
        assert_eq!(director.penalized_sequences(0, &mut members), 0);
        assert!(rows.is_empty() && members.is_empty());
        assert_eq!(director.calculate_score(), SoftScore::of(-2));
        assert_eq!(director.penalized_rows(0, None, &mut rows), 4);
        assert_eq!(rows, [line + 2]);
        assert_eq!(director.penalized_sequences(0, &mut members), 3);
        assert_eq!(members, [member(0, line, 5), member(0, line + 2, 9)]);
        let analyses = director.constraint_analyses();
        assert_eq!(analyses.len(), 2);
        for (analysis, expected) in analyses.iter().zip([&rows[..], &[line, line + 2][..]]) {
            assert_eq!(analysis.matches.len(), 1);
            let entities = &analysis.matches[0].justification.entities;
            assert_eq!(entities.len(), expected.len());
            for (entity, &row) in entities.iter().zip(expected) {
                assert_eq!(
                    entity.display,
                    format!("{:?}", director.working_solution().jobs[row])
                );
            }
        }
    }
}

#[test]
fn projected_replacements_interleave_dense_swaps_while_slots_are_disabled() {
    let mut constraint = ConstraintFactory::<Plan, SoftScore>::new()
        .for_each(source(
            work as fn(&Plan) -> &[Work],
            ChangeSource::Descriptor(0),
        ))
        .project(WorkTwoEntries)
        .group_by(|e: &Entry| e.bucket, indexed_presence(|e: &Entry| e.delta))
        .penalize(|k: &usize, _: &IndexedPresence| SoftScore::of(i64::from(*k != 1)))
        .named("except one")
        .reward(|k: &usize, _: &IndexedPresence| SoftScore::of(if *k < 2 { -1 } else { 1 }))
        .named("low buckets");
    let plan = plan(2);
    let disabled = &[0, 0];
    constraint.initialize_all_weighted(&plan, disabled);
    constraint.on_retract_all_weighted(&plan, 1, 0, disabled);
    let mut members = Vec::new();
    assert_eq!(
        constraint.append_penalized_sequences_all(0, Some(disabled), &mut members),
        0
    );
    // Replacing 0 moves 3 into its place. Replacing 1 then moves the new 0.
    assert_eq!(
        constraint.append_penalized_sequences_all(0, None, &mut members),
        10
    );
    assert_eq!(
        members,
        [
            member(0, 3, 0),
            member(1, 0, 5),
            member(2, 2, 0),
            member(2, 3, 0),
            member(4, 0, 5),
            member(4, 2, 0)
        ]
    );
    constraint.on_insert_all_weighted(&plan, 1, 0, disabled);
    for _ in 0..2 {
        members.clear();
        assert_eq!(
            constraint.append_penalized_sequences_all(0, Some(&[1, 2]), &mut members),
            12
        );
        assert_eq!(
            members,
            [
                member(0, 3, 0),
                member(1, 0, 5),
                member(1, 1, 9),
                member(3, 2, 0),
                member(3, 3, 0),
                member(5, 0, 5),
                member(5, 2, 0),
                member(5, 1, 9)
            ]
        );
    }
}
