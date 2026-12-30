use super::*;
use crate::heuristic::r#move::list_kernel::RepairBudget;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::stream::ConstraintFactory;
use solverforge_scoring::ConstraintSet;
use std::cell::Cell;

fn plan() -> CompoundSolution {
    CompoundSolution {
        left: [5, 4, 6, 8, 7].map(Some).into(),
        right: vec![],
        pinned_right: None,
        score: None,
    }
}

fn interval() -> CompoundScalarMove<'static, CompoundSolution> {
    let edits = [1, 6, 9, 1, 8]
        .into_iter()
        .enumerate()
        .map(|(row, value)| {
            compound_edit(0, row, 0, "left", Some(value), get_left, set_left)
                .with_value_is_legal(|s, _, _, _| s.left[0] == Some(5))
        })
        .collect();
    CompoundScalarMove::interval_trial("interval", edits, vec![2, 3, 4, 5])
}

fn director() -> ScoreDirector<CompoundSolution, impl ConstraintSet<CompoundSolution, SoftScore>> {
    fn rows(s: &CompoundSolution) -> &[Option<usize>] {
        &s.left
    }
    let cost = ConstraintFactory::<CompoundSolution, SoftScore>::new()
        .for_each(source(
            rows as fn(&CompoundSolution) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ))
        .penalize(|v: &Option<usize>| SoftScore::of(v.unwrap() as i64))
        .named("cost");
    let descriptor = SolutionDescriptor::new("CompoundSolution", TypeId::of::<CompoundSolution>())
        .with_entity(
            EntityDescriptor::new("Left", TypeId::of::<Option<usize>>(), "left").with_extractor(
                Box::new(EntityCollectionExtractor::new(
                    "Left",
                    "left",
                    |s: &CompoundSolution| &s.left,
                    |s: &mut CompoundSolution| &mut s.left,
                )),
            ),
        );
    ScoreDirector::with_descriptor(plan(), (cost,), descriptor, |s, _| s.left.len())
}

fn fresh(s: &CompoundSolution) -> SoftScore {
    SoftScore::of(-s.left.iter().flatten().map(|&v| v as i64).sum::<i64>())
}

#[test]
fn selected_single_row_lends_the_original_edit_index() {
    let edits = [2, 4].map(|row| compound_edit(0, row, 0, "left", Some(1), get_left, set_left));
    let mut trial = CompoundScalarMove::interval_trial("interval", edits.into(), vec![1, 2]);
    assert!(trial.entity_indices().is_empty());
    trial.select_prefix(1);
    assert_eq!(trial.entity_indices(), &[2]);
    assert!(std::ptr::eq(
        &trial.entity_indices()[0],
        &trial.edits()[0].entity_index
    ));
}

#[test]
fn cutoff_settles_best_complete_prefix_and_commit_matches_fresh_score() {
    // The second endpoint loses to the first, the third beats both.
    for (limit, score, end, edits, inner) in [
        (Some(0), -28, 2, 2, 0),
        (Some(1), -28, 2, 3, 1),
        (Some(2), -24, 4, 4, 2),
        (Some(3), -24, 4, 5, 3),
        (None, -24, 4, 5, 3),
    ] {
        let mut d = director();
        assert_eq!(d.calculate_score(), fresh(&plan()));
        let mark = d.snapshot_score_state();
        let mut trial = interval();
        let mut budget = RepairBudget::new(&|| false, limit);
        assert_eq!(
            trial.trial_prefixes(&mut d, &mut budget),
            Some((SoftScore::of(score), end))
        );
        assert!(!budget.interrupted && budget.record.scalar_scored);
        assert_eq!((budget.record.edits, budget.record.scores), (edits, inner));
        assert_eq!(d.snapshot_score_state(), mark);
        assert_eq!(d.working_solution().left, plan().left);
        trial.select_prefix(end);
        assert_eq!(trial.prefix_ends(), None);
        assert_eq!(trial.edits().len(), end);
        assert_eq!(trial.entity_indices(), &[0, 1, 2, 3][..end]);
        let undo = trial.do_move(&mut d);
        let expected = if end == 2 {
            [1, 6, 6, 8, 7]
        } else {
            [1, 6, 9, 1, 7]
        };
        assert_eq!(d.working_solution().left, expected.map(Some));
        assert_eq!(d.calculate_score(), SoftScore::of(score));
        assert_eq!(d.calculate_score(), fresh(d.working_solution()));
        trial.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().left, plan().left);
        assert_eq!(d.calculate_score(), fresh(&plan()));
    }
}

#[test]
fn cancellation_discards_winner_and_restores_incremental_state_at_every_boundary() {
    for (limit, endpoints) in [(Some(0), 1), (Some(1), 2), (Some(2), 3), (None, 4)] {
        let polls = Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            false
        };
        let mut d = director();
        d.calculate_score();
        let mut budget = RepairBudget::new(&stop, limit);
        assert!(interval().trial_prefixes(&mut d, &mut budget).is_some());
        let mut observed = vec![false; endpoints + 1];
        for stop_at in 0..polls.get() {
            let mut d = director();
            d.calculate_score();
            let mark = d.snapshot_score_state();
            let calls = Cell::new(0);
            let stop = || calls.replace(calls.get() + 1) == stop_at;
            let mut budget = RepairBudget::new(&stop, limit);
            assert_eq!(interval().trial_prefixes(&mut d, &mut budget), None);
            assert!(budget.interrupted);
            let record = budget.record;
            let n = record.scores as usize + usize::from(record.scalar_scored);
            observed[n] = true;
            assert_eq!(record.scalar_scored, n != 0);
            assert_eq!(record.edits, [0, 2, 3, 4, 5][n]);
            assert_eq!(d.snapshot_score_state(), mark);
            assert_eq!(d.working_solution().left, plan().left);
            let mut next = interval();
            next.select_prefix(2);
            next.do_move(&mut d);
            assert_eq!(d.calculate_score(), fresh(d.working_solution()));
        }
        assert!(observed.into_iter().all(|seen| seen));
    }
}

#[test]
fn tied_boundaries_keep_earliest_and_never_replay_edits() {
    let mut d = RecordingCompoundDirector::new(plan());
    let mut budget = RepairBudget::new(&|| false, None);
    assert_eq!(
        interval().trial_prefixes(&mut d, &mut budget),
        Some((SoftScore::ZERO, 2))
    );
    assert_eq!(d.scores, 4);
    assert_eq!(d.after_snapshots[..5], [(Some(1), Some(6)); 5]);
    assert_eq!(d.after_snapshots[5..], [(Some(5), Some(4)); 5]);
}

#[test]
fn invalid_bucket_never_applies_a_partial_prefix() {
    for (row, winner) in [(1, None), (3, Some((SoftScore::ZERO, 2)))] {
        let edits = (0..4)
            .map(|i| {
                compound_edit(
                    0,
                    i,
                    0,
                    "left",
                    Some(if i == row { 2 } else { 3 }),
                    get_left,
                    set_left,
                )
                .with_value_is_legal(legal_to_three)
            })
            .collect();
        let trial = CompoundScalarMove::interval_trial("interval", edits, vec![2, 3, 4]);
        let mut d = RecordingCompoundDirector::new(plan());
        let mut budget = RepairBudget::new(&|| false, None);
        assert_eq!(trial.trial_prefixes(&mut d, &mut budget), winner);
        assert_eq!(budget.record.scalar_scored, winner.is_some());
        assert_eq!(budget.record.edits, if row == 1 { 0 } else { 3 });
        assert_eq!(d.working_solution().left, plan().left);
    }
}
