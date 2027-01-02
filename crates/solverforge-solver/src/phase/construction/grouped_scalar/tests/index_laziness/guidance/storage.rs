#[path = "nomination.rs"]
mod nomination;

use super::*;
use crate::heuristic::r#move::Move;
use crate::stats::choice::Trial;
use solverforge_scoring::stream::{
    collector::{consecutive_runs, Runs},
    ConstraintFactory,
};

#[derive(Clone, Debug)]
struct Disk {
    pages: Vec<(Option<usize>, usize)>,
    score: Option<SoftScore>,
}

impl solverforge_core::domain::PlanningSolution for Disk {
    type Score = SoftScore;
    const HAS_PINNED_ENTITIES: bool = true;

    fn is_entity_pinned(&self, descriptor: usize, row: usize) -> bool {
        descriptor == 0 && self.pages[row].1 == 43
    }

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

#[test]
fn fixed_history_boundary_promotes_scarce_edit_then_restores_ordinary_order() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Page",
        |disk: &Disk| disk.pages.len(),
        "file",
        |disk, row, _| disk.pages[row].0,
        |disk, row, _, value| disk.pages[row].0 = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, row, _| match row {
                0 => &[0, 1],
                1 => &[0, 2],
                _ => &[0, 1, 2, 2],
            },
        },
        true,
    );
    let groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("storage", ScalarTarget::from_descriptor_index(0, "file"))
                .with_required_entity(|_: &Disk, _| true)
                .with_sequence_key(|disk: &Disk, row, _| Some(disk.pages[row].1))
                // Only one page may move into the shared spare allocation.
                .with_capacity_key(|_, _, file| (file != 0).then_some(7)),
        ],
        &[slot],
    );
    let penalty = ConstraintFactory::<Disk, SoftScore>::new()
        .for_each(source(
            (|d: &Disk| d.pages.as_slice()) as fn(&Disk) -> &[(Option<usize>, usize)],
            ChangeSource::Descriptor(0),
        ))
        .group_by(
            |page: &(Option<usize>, usize)| page.0,
            consecutive_runs(|page: &(Option<usize>, usize)| page.1 as i64),
        )
        .penalize(|_: &Option<usize>, runs: &Runs| SoftScore::of(i64::from(runs.len() > 1)))
        .named("Fragmentation");
    // Fixed page 43 makes 44 interior but cannot supply file 2. Counting
    // either its domain or the duplicate at 45 would tie files 1 and 2.
    let pages = [(Some(0), 44), (Some(0), 43), (Some(0), 45)];
    let mut director = ScoreDirector::new(
        Disk {
            pages: pages.into(),
            score: None,
        },
        (penalty,),
    );
    assert_eq!(director.calculate_score(), SoftScore::of(0));
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(16), false);
    let mut pool = None;
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    work.learn_family = true;
    work.protect_effects = true;
    for (generation, guided) in [(0, true), (2, false), (4, true)] {
        work.start_step();
        let mut cursor = selector.open_group(
            &groups,
            &mut pool,
            &director,
            MoveStreamContext::default().at_generation(generation),
        );
        let mut trace = Vec::new();
        loop {
            let id = cursor.pull_group(
                director.working_solution(),
                &mut || false,
                &mut work,
                |d, subset, rows| director.penalized_rows(d, subset, rows),
                |d, members| {
                    let reads = director.penalized_sequences(d, members);
                    assert!(members.is_empty());
                    reads
                },
            );
            work.attempt(0, 0, id.is_some(), false);
            let Some(id) = id else {
                work.consume(0, Trial::Unscored);
                break;
            };
            let candidate = cursor.take_candidate(id);
            let [edit] = candidate.edits() else { panic!() };
            let row = edit.entity_index;
            let undo = candidate.do_move(&mut director);
            let after = &director.working_solution().pages;
            assert_eq!(after[1], pages[1]);
            trace.push((row, after[row].0.unwrap()));
            assert_eq!(
                director.calculate_score(),
                SoftScore::of(-i64::from(row == 0))
            );
            candidate.undo_move(&mut director, undo);
            assert_eq!(director.working_solution().pages, pages);
            assert_eq!(director.calculate_score(), SoftScore::of(0));
            work.trial(0, 1, true);
            work.consume(0, Trial::Reject);
        }
        pool = cursor.into_pooled_assignment();
        let state = pool.as_deref().and_then(Option::as_ref).unwrap();
        assert_eq!(state.guide_penalties, guided);
        assert_eq!(state.sequence_target, None);
        if guided {
            assert_eq!(trace, [(2, 2), (2, 1), (0, 1)]);
        } else {
            assert_eq!(trace, [(0, 1), (2, 1), (2, 2)]);
        }
    }
}

#[test]
fn unrelated_domain_uses_same_cursor() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Page",
        |disk: &Disk| disk.pages.len(),
        "file",
        |disk, row, _| disk.pages[row].0,
        |disk, row, _, value| disk.pages[row].0 = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("storage", ScalarTarget::from_descriptor_index(0, "file"))
                .with_required_entity(|_: &Disk, _| true)
                .with_sequence_key(|disk: &Disk, row, _| Some(disk.pages[row].1)),
        ],
        &[slot],
    );
    let penalty = ConstraintFactory::<Disk, SoftScore>::new()
        .for_each(source(
            (|d: &Disk| d.pages.as_slice()) as fn(&Disk) -> &[(Option<usize>, usize)],
            ChangeSource::Descriptor(0),
        ))
        .group_by(
            |page: &(Option<usize>, usize)| page.0,
            consecutive_runs(|page: &(Option<usize>, usize)| page.1 as i64),
        )
        .penalize(|file: &Option<usize>, runs: &Runs| {
            SoftScore::of(i64::from(*file == Some(1) && runs.len() > 1))
        })
        .named("Fragmented index file");
    let pages = [
        (Some(1), 46),
        (Some(0), 40),
        (Some(1), 41),
        (Some(1), 43),
        (Some(0), 42),
    ];
    let mut director = ScoreDirector::new(
        Disk {
            pages: pages.into(),
            score: None,
        },
        (penalty,),
    );
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(1), false);
    let gap = AssignmentMoveFamily::ValueRunGapSwap as usize;
    // Replay identical one-candidate decisions from the same disk image. Both
    // controls use the smooth scheduler. Only the learned arm settles its window.
    let mut replay = |learn: bool, guided: bool| {
        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        work.learn_family = true;
        work.protect_effects = true;
        let mut turns = Vec::new();
        let mut repairs = 0;
        let warmup = 16 * FAMILY_COUNT;
        for step in 0..warmup + 8 * FAMILY_COUNT {
            if step == warmup && learn {
                assert!(work.policies[1].as_mut().unwrap().finish());
            }
            work.start_step();
            let nominate = step < warmup || guided;
            assert_eq!(director.calculate_score(), SoftScore::of(-1));
            let mut cursor = selector.open_group(
                &groups,
                &mut None,
                &director,
                MoveStreamContext::default().at_generation(0),
            );
            let id = cursor
                .pull_group(
                    director.working_solution(),
                    &mut || false,
                    &mut work,
                    |d, subset, rows| director.penalized_rows(d, subset, rows),
                    |d, members| {
                        let reads = director.penalized_sequences(d, members);
                        let mut points =
                            members.iter().map(|m| (m.row, m.point)).collect::<Vec<_>>();
                        points.sort_unstable();
                        assert_eq!(points, [(0, 46), (2, 41), (3, 43)]);
                        if !nominate {
                            members.clear();
                        }
                        reads
                    },
                )
                .unwrap();
            let candidate = cursor.take_candidate(id);
            let state = cursor.into_pooled_assignment().unwrap().unwrap();
            assert_eq!(state.sequence_target, nominate.then_some(1));
            let undo = candidate.do_move(&mut director);
            let score = director.calculate_score();
            let after = &director.working_solution().pages;
            assert_eq!(after[3], pages[3]);
            let covered = after.iter().filter(|p| p.0 == Some(1)).count() == 3
                && after.iter().filter(|p| p.0 == Some(0)).count() == 2;
            let repaired = covered && score == SoftScore::of(0);
            work.attempt(0, 0, true, false);
            work.trial(0, 1, true);
            work.report.consumed.clear();
            work.consume(
                0,
                if repaired {
                    Trial::Retain(step)
                } else {
                    Trial::Reject
                },
            );
            if repaired {
                work.commit(step, None, |_, _, counts| counts.direct_gain += 1);
            }
            let lane = work
                .report
                .consumed
                .iter()
                .find(|e| e.1 != 0 && e.3)
                .unwrap()
                .1
                - 1;
            if step >= warmup {
                turns.push(lane);
                if lane == gap {
                    assert!(covered);
                    assert_eq!(repaired, guided);
                    repairs += usize::from(repaired);
                    if guided {
                        assert_eq!(after[4], (Some(1), 42));
                        assert_eq!(after[0], (Some(0), 46));
                    } else {
                        assert_eq!(after[2], (Some(0), 41));
                        assert_eq!(after[1], (Some(1), 40));
                    }
                }
            }
            candidate.undo_move(&mut director, undo);
            assert_eq!(director.working_solution().pages, pages);
        }
        let shares = work.policies[1].as_ref().unwrap().weights();
        assert_eq!(shares.iter().min() != shares.iter().max(), learn);
        (shares, turns, repairs)
    };
    let mut fixed = None;
    for learn in [false, true] {
        let (shares, turns, repairs) = replay(learn, true);
        let (control, ordinary, misses) = replay(learn, false);
        assert_eq!(shares, control);
        assert_eq!(turns, ordinary);
        assert_eq!(misses, 0);
        assert!(repairs > 0);
        if let Some(previous) = fixed.replace(turns) {
            assert_ne!(previous, ordinary);
        }
    }
}
