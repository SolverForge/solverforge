#[path = "guidance_pressure.rs"]
mod pressure;

use super::*;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
use crate::stats::choice::Ledger;
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{Director, IncrementalUniConstraint};

#[test]
fn only_committed_guided_opens_read_penalties() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, entity, _| plan.values[entity],
        |plan, entity, _, value| plan.values[entity] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[1],
        },
        true,
    );
    let mut group = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "assignment",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_required_entity(|_: &Plan, _| true)],
        &[slot],
    )
    .remove(0);
    group
        .assignment_mut()
        .expect("assignment binding")
        .target_mut()
        .set_construction_binding_index(0);
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(8), false);

    let constraint = IncrementalUniConstraint::new(
        ConstraintRef::new("", "Avoid two"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.values.as_slice()) as fn(&Plan) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, v: &Option<usize>| *v == Some(2),
        |_: &Option<usize>| SoftScore::of(1),
        false,
    );
    let mut director = ScoreDirector::new(
        Plan {
            values: vec![Some(0), Some(0), Some(2)],
            score: None,
        },
        (constraint,),
    );
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    let mut pool = None;
    let committed = MoveStreamContext::default().at_generation(0);
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    for (context, adaptive, expected, reads) in [
        (committed, true, &[2usize][..], 3),
        (committed, true, &[2], 0),
        (committed.preview(), true, &[], 0),
        (committed, false, &[], 0),
        (committed.at_generation(1), true, &[], 0),
        (committed.at_generation(2), true, &[2], 3),
    ] {
        let mut cursor = selector.open_group(groups, &mut pool, &director, context);

        work.learn_family = adaptive;
        work.protect_effects = adaptive;
        let mut inspected = 0;
        let id = cursor
            .pull_group(
                director.working_solution(),
                &mut || false,
                &mut work,
                |descriptor, subset, rows| {
                    inspected = director.penalized_rows(descriptor, subset, rows);
                    inspected
                },
                |_, _| panic!("no sequence metadata"),
            )
            .expect("ordinary discovery remains reachable");
        assert!(cursor.candidate(id).is_some());
        assert_eq!(inspected, reads);
        pool = cursor.into_pooled_assignment();
        let base = pool.as_deref().and_then(Option::as_ref).unwrap();
        assert_eq!(base.guide_penalties, !expected.is_empty());
        if !expected.is_empty() {
            let active = work.penalties.active(0).unwrap();
            assert_eq!(active.len(), expected.len());
            assert!(active.contains(&2));
        }
    }

    // A speculative repair must never repopulate the committed index.
    director.before_variable_changed(0, 2);
    director.working_solution_mut().values[2] = Some(0);
    director.after_variable_changed(0, 2);
    assert_eq!(director.calculate_score(), SoftScore::of(0));
    let mut trial = selector.open_group(groups, &mut None, &director, committed.preview());
    trial
        .pull_group(
            director.working_solution(),
            &mut || false,
            &mut work,
            |_, _, _| panic!("query during trial"),
            |_, _| panic!("sequence query during trial"),
        )
        .unwrap();
    assert!(work.penalties.active(0).unwrap().contains(&2));
    director.before_variable_changed(0, 2);
    director.working_solution_mut().values[2] = Some(2);
    director.after_variable_changed(0, 2);
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    assert!(work.penalties.active(0).unwrap().contains(&2));

    // Two commits between guided steps, with repeated notifications on one row.
    let mut revision = committed.at_generation(2).committed_generation.unwrap();
    for (row, value) in [(2, 0), (1, 2)] {
        director.before_variable_changed(0, row);
        director.working_solution_mut().values[row] = Some(value);
        director.after_variable_changed(0, row);
        work.penalties.commit(Some(revision), |index| {
            index.changed(0, row, true);
            index.changed(0, row, true);
        });
        revision = revision.checked_add(1).unwrap();
        assert!(work.penalties.active(0).is_none());
    }
    let reads = work
        .penalties
        .refresh(revision, 0, |descriptor, subset, rows| {
            assert_eq!(subset.unwrap(), [1, 2]);
            director.penalized_rows(descriptor, subset, rows)
        });
    assert_eq!(reads, 2);
    let active = work.penalties.active(0).unwrap();
    assert_eq!(active.len(), 1);
    assert!(active.contains(&1));
    let binding = group.assignment().unwrap();
    pressure::assert_committed_edit(binding, director.working_solution(), &mut work);
    // A list write can invalidate scalar shadows beyond its owner.
    work.penalties
        .commit(Some(revision), |index| index.changed(1, 0, false));
    assert!(work.penalties.active(0).is_none());
    assert_eq!(
        work.penalties.refresh(
            revision.checked_add(1).unwrap(),
            0,
            |descriptor, subset, rows| {
                assert!(subset.is_none());
                director.penalized_rows(descriptor, subset, rows)
            }
        ),
        3
    );
    // A director without attributable penalties still exposes ordinary moves.
    let unsupported = ScoreDirector::new(
        Plan {
            values: vec![Some(0), Some(2), Some(0)],
            score: None,
        },
        (),
    );
    let mut ordinary = selector.open_group(groups, &mut None, &unsupported, committed);
    let mut fresh = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    fresh.protect_effects = true;
    fresh.learn_family = true;
    let id = ordinary
        .pull_group(
            unsupported.working_solution(),
            &mut || false,
            &mut fresh,
            |d, s, r| unsupported.penalized_rows(d, s, r),
            |_, _| unreachable!(),
        )
        .unwrap();
    assert!(ordinary.candidate(id).is_some());
    assert!(fresh.penalties.active(0).is_none());
}
#[test]
fn sequence_guidance_rotates_real_gap_repairs_without_losing_candidates() {
    use crate::phase::construction::grouped_scalar::{
        assignment_state::ScalarAssignmentState,
        assignment_value_index::assigned_value_sequence_index,
        assignment_value_run::ValueRunGapSwapCursor,
    };
    use solverforge_scoring::stream::{
        collector::{consecutive_runs, Runs},
        ConstraintFactory,
    };
    #[derive(Clone, Debug)]
    struct Schedule {
        slots: Vec<(Option<usize>, usize)>,
        score: Option<SoftScore>,
    }
    impl solverforge_core::domain::PlanningSolution for Schedule {
        type Score = SoftScore;
        fn score(&self) -> Option<SoftScore> {
            self.score
        }
        fn set_score(&mut self, score: Option<SoftScore>) {
            self.score = score;
        }
    }
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Slot",
        |s: &Schedule| s.slots.len(),
        "line",
        |s, i, _| s.slots[i].0,
        |s, i, _, v| s.slots[i].0 = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let group = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("line", ScalarTarget::from_descriptor_index(0, "line"))
                .with_sequence_key(|s: &Schedule, i, _| Some(s.slots[i].1)),
        ],
        &[slot],
    )
    .remove(0);
    let groups = std::slice::from_ref(&group);
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(4096), false);
    let ScalarGroupBindingKind::Assignment(ref binding) = group.kind else {
        panic!()
    };
    let penalty = ConstraintFactory::<Schedule, SoftScore>::new()
        .for_each(source(
            (|s: &Schedule| s.slots.as_slice()) as fn(&Schedule) -> &[(Option<usize>, usize)],
            ChangeSource::Descriptor(0),
        ))
        .group_by(
            |slot: &(Option<usize>, usize)| slot.0,
            consecutive_runs(|slot: &(Option<usize>, usize)| slot.1 as i64),
        )
        .penalize(|line: &Option<usize>, runs: &Runs| {
            SoftScore::of(i64::from(*line == Some(1) && runs.len() > 1))
        })
        .named("Line one fragmentation");
    let mut director = ScoreDirector::new(
        Schedule {
            slots: vec![
                (Some(0), 0),
                (Some(1), 1),
                (Some(0), 2),
                (Some(1), 3),
                (Some(1), 6),
            ],
            score: None,
        },
        (penalty,),
    );
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    let mut members = vec![];
    director.penalized_sequences(0, &mut members);
    assert_eq!(members.len(), 3);
    let solution = director.working_solution();
    let mut state = ScalarAssignmentState::new(binding, solution);
    let opts = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 64, 0);
    let walk = |state: &mut ScalarAssignmentState| {
        let index = assigned_value_sequence_index(state, opts);
        let mut cursor = ValueRunGapSwapCursor::new(opts, &index);
        let mut all = vec![];
        while let Some(mov) = cursor.next(&index, binding, solution, state, &mut || false) {
            all.push(
                mov.edits()
                    .iter()
                    .map(|edit| (edit.entity_index, edit.to_value))
                    .collect::<Vec<_>>(),
            );
        }
        all
    };
    let mut ordinary = walk(&mut state);
    assert_eq!(ordinary[0][0], (1, Some(0)));
    state.target_sequence(&mut members);
    let mut guided = walk(&mut state);
    assert_eq!(guided[0], [(2, Some(1)), (4, Some(0))]);
    // Keep family shares fixed and vary only the scorer coordinate on the same open.
    let enumerate = |generation, adaptive, mismatch: bool| {
        use crate::stats::choice::Trial;
        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        work.learn_family = adaptive;
        work.protect_effects = adaptive;
        let mut cursor = selector.open_group(
            groups,
            &mut None,
            &director,
            MoveStreamContext::default().at_generation(generation),
        );
        let mut edits = Vec::new();
        let mut queries = 0;
        loop {
            let id = cursor.pull_group(
                solution,
                &mut || false,
                &mut work,
                |d, s, r| director.penalized_rows(d, s, r),
                |d, r| {
                    queries += 1;
                    let reads = director.penalized_sequences(d, r);
                    if mismatch {
                        r[0].point = -1;
                    }
                    reads
                },
            );
            work.attempt(0, 0, id.is_some(), false);
            work.consume(0, Trial::Unscored);
            let Some(id) = id else { break };
            let m = cursor.take_candidate(id);
            let mut rows = m
                .edits()
                .iter()
                .map(|e| (e.entity_index, e.to_value))
                .collect::<Vec<_>>();
            rows.sort_unstable();
            edits.push(rows);
        }
        let enabled = adaptive && generation % 2 == 0;
        assert_eq!(queries, usize::from(enabled));
        let state = cursor.into_pooled_assignment().unwrap().unwrap();
        assert_eq!(state.sequence_target, (enabled && !mismatch).then_some(1));
        assert!(work.penalties.active(0).is_none());
        assert!(edits.contains(&guided[0]));
        assert!(edits.len() < 4096);
        edits
    };
    let mut targeted = enumerate(0, true, false);
    assert_eq!(targeted[0], guided[0]);

    targeted.sort_unstable();
    for (step, learn, mismatch) in [(0, false, false), (1, true, false), (0, true, true)] {
        let mut control = enumerate(step, learn, mismatch);
        assert_eq!(control[0], [(0, Some(1)), (1, Some(0))]);
        control.sort_unstable();
        assert_eq!(control, targeted);
    }
    let winner = &targeted[targeted.binary_search(&guided[0]).unwrap()];
    guided.sort();
    ordinary.sort();
    assert_eq!(ordinary, guided);
    state.target_sequence(&mut members[..1]);
    assert!(state.sequence_target.is_none());
    let mut repaired = [0; 2];
    for &(row, to) in winner {
        director.before_variable_changed(0, row);
        director.working_solution_mut().slots[row].0 = to;
        director.after_variable_changed(0, row);
    }
    for &(line, _) in &director.working_solution().slots {
        repaired[line.unwrap()] += 1;
    }
    assert_eq!(repaired, [2, 3]);
    assert_eq!(director.calculate_score(), SoftScore::of(0));
}
#[test]
fn scarce_legal_support_precedes_equally_loaded_values() {
    use crate::phase::construction::grouped_scalar::assignment_state::ScalarAssignmentState;
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.values.len(),
        "value",
        |p, i, _| p.values[i],
        |p, i, _, v| p.values[i] = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, i, _| match i {
                0 => &[0, 1, 2, 2, 3],
                1 => &[0, 1, 2],
                _ => &[3, 1],
            },
        },
        true,
    );
    let group = bind_scalar_groups(
        vec![ScalarGroup::assignment(
            "allocation",
            ScalarTarget::from_descriptor_index(0, "value"),
        )
        .with_capacity_key(|_: &Plan, i, v| {
            Some(if v == 3 {
                99
            } else if i == 1 && v == 2 {
                10
            } else {
                i + 10
            })
        })],
        &[slot],
    )
    .remove(0);
    let ScalarGroupBindingKind::Assignment(binding) = group.kind else {
        panic!()
    };
    let plan = Plan {
        values: vec![Some(0), Some(0), Some(3)],
        score: None,
    };
    let opts = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 64, 0);
    for (guided, expected) in [(false, 1), (true, 2)] {
        let mut state = ScalarAssignmentState::new(&binding, &plan);
        state.guide_penalties = guided;
        let AssignmentFamilyCursor::EntityValues(mut cursor) =
            AssignmentFamilyCursor::reassignment(
                &binding,
                &plan,
                &mut state,
                opts,
                &mut (),
                &mut || false,
            )
            .unwrap()
        else {
            panic!()
        };
        let mov = cursor
            .next(&binding, &plan, &mut state, &mut vec![], &mut || false)
            .unwrap();
        assert_eq!(mov.edits()[0].to_value, Some(expected));
    }
}

#[test]
fn interrupted_pressure_ranking_reopens_without_a_partial_order() {
    use crate::phase::construction::grouped_scalar::assignment_state::ScalarAssignmentState;
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    static READS: AtomicUsize = AtomicUsize::new(0);
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.values.len(),
        "value",
        |p, i, _| p.values[i],
        |p, i, _, v| p.values[i] = v,
        ValueSource::CountableRange { from: 0, to: 1024 },
        true,
    );
    let spec = ScalarGroup::assignment("pressure", ScalarTarget::from_descriptor_index(0, "value"))
        .with_sequence_key(|_: &Plan, i, _| {
            READS.fetch_add(1, Ordering::Relaxed);
            Some(i)
        });
    let ScalarGroupBindingKind::Assignment(binding) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!()
    };
    let plan = Plan {
        values: vec![Some(0)],
        score: None,
    };
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    let opts =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), Some(1024), 64, 0);
    let AssignmentFamilyCursor::EntityValues(mut cursor) = AssignmentFamilyCursor::reassignment(
        &binding,
        &plan,
        &mut state,
        opts,
        &mut (),
        &mut || false,
    )
    .unwrap() else {
        panic!()
    };
    READS.store(0, Ordering::Relaxed);
    let mut edits = Vec::new();
    assert!(cursor
        .next(&binding, &plan, &mut state, &mut edits, &mut || READS
            .load(Ordering::Relaxed)
            != 0)
        .is_none());
    let reads = READS.swap(0, Ordering::Relaxed);
    assert!(
        (1..=GENERATION_POLL_INTERVAL).contains(&reads),
        "{reads} callbacks"
    );
    assert!(cursor.values.is_empty());
    let mov = cursor
        .next(&binding, &plan, &mut state, &mut edits, &mut || false)
        .unwrap();
    assert_eq!(mov.edits()[0].to_value, Some(1));
    assert!(cursor.values.iter().copied().eq((1..1024).chain([0])));
}
