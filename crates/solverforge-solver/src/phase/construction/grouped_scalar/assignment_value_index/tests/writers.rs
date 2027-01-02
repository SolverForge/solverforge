//! Shadows decide sequence keys, so one write can move rows it never names.
use super::*;
use crate::builder::selector::GroupedScalarSelector;
use crate::heuristic::r#move::{CompoundScalarMove, Move};
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
use crate::scope::SolverScope;
use solverforge_scoring::ScoreDirector;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
struct Roster {
    workers: Vec<Option<usize>>,
    slots: Vec<Option<usize>>,
    origin: usize,
}

impl PlanningSolution for Roster {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        None
    }
    fn set_score(&mut self, _: Option<SoftScore>) {}
    fn update_all_shadows(&mut self) {
        // Worker 1 on the first row spreads the paired rows and drops row 3.
        let spread = self.workers[0] == Some(1);
        self.slots = (0..self.workers.len())
            .map(|row| match spread {
                true => (row != 3).then_some(self.origin + row),
                false => Some(self.origin + row / 2),
            })
            .collect();
    }
    fn update_entity_shadows(&mut self, _: usize, row: usize) {
        if row == 0 {
            self.update_all_shadows();
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Writer {
    Open,
    Commit,
    RejectedTrials,
    ReverseCommit,
    ProblemChange,
}

#[test]
fn shadow_rekeys_keep_retained_axes_equal_to_a_rebuild_after_each_writer() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Roster| p.workers.len(),
        "worker",
        |p, row, _| p.workers[row],
        |p, row, _, value| p.workers[row] = value,
        ValueSource::CountableRange { from: 0, to: 3 },
        true,
    );
    let mut groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("axes", ScalarTarget::from_descriptor_index(0, "worker"))
                .with_sequence_key(|p: &Roster, row, _| p.slots[row]),
        ],
        &[slot],
    );
    groups[0]
        .assignment_mut()
        .unwrap()
        .target_mut()
        .set_construction_binding_index(0);
    let ScalarGroupBindingKind::Assignment(binding) = &groups[0].kind else {
        unreachable!()
    };
    let set_first = |worker| {
        CompoundScalarMove::new(
            "writer",
            vec![binding.target().compound_edit(0, Some(worker))],
        )
    };
    let selector = GroupedScalarSelector::new(0, None, Some(4096), false);
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 8, 3);
    let paired = [Some(0), Some(0), Some(1), Some(1), Some(2), None];
    let spread = [Some(1), Some(0), Some(1), Some(1), Some(2), None];
    let filled = [Some(0), Some(0), Some(1), Some(1), Some(2), Some(2)];
    let pairs = [0, 0, 1, 1, 2, 2].map(Some);
    let gap = [Some(0), Some(1), Some(2), None, Some(4), Some(5)];
    let mut scope = SolverScope::new(ScoreDirector::simple_zero(Roster {
        workers: paired.into(),
        slots: Vec::new(),
        origin: 0,
    }));
    scope.initialize_working_solution_as_best();
    let mut pool = None;
    let mut updates = 0;
    for (writer, workers, slots) in [
        (Writer::Open, paired, pairs),
        (Writer::Commit, spread, gap),
        (Writer::RejectedTrials, spread, gap),
        (Writer::ReverseCommit, paired, pairs),
        // Every value keeps its count while every sequence key is replaced.
        (Writer::ProblemChange, filled, [7, 7, 8, 8, 9, 9].map(Some)),
    ] {
        match writer {
            Writer::Open => {}
            Writer::Commit => scope.apply_committed_move(&set_first(1)),
            Writer::RejectedTrials => {
                let trial = set_first(2);
                let director = scope.score_director_mut();
                for _ in 0..64 {
                    let undo = trial.do_move(director);
                    assert_eq!(director.working_solution().slots, pairs);
                    trial.undo_move(director, undo);
                }
            }
            Writer::ReverseCommit => scope.apply_committed_move(&set_first(0)),
            Writer::ProblemChange => {
                let change = crate::ClosureProblemChange::<Roster, _>::new("shift", |d| {
                    let plan = d.working_solution_mut();
                    plan.workers[5] = Some(2);
                    plan.origin = 7;
                });
                scope.apply_problem_changes(vec![Box::new(change)]).unwrap();
            }
        }
        let plan = scope.working_solution();
        assert_eq!(plan.workers, workers, "{writer:?}");
        assert_eq!(plan.slots, slots, "{writer:?}");

        // Open through the pool so the committed generation is the only notice.
        let context =
            MoveStreamContext::default().at_generation(scope.working_solution_generation());
        let mut warm = selector.open_group(&groups, &mut pool, scope.score_director(), context);
        let mut cold = selector.open_group(&groups, &mut None, scope.score_director(), context);
        loop {
            let id = warm.next_candidate(plan);
            assert_eq!(id, cold.next_candidate(plan), "{writer:?}");
            let Some(id) = id else { break };
            let (warm, cold) = (warm.take_candidate(id), cold.take_candidate(id));
            let edits = |mov: &CompoundScalarMove<'_, Roster>| {
                mov.edits()
                    .iter()
                    .map(|edit| (edit.entity_index, edit.to_value))
                    .collect::<Vec<_>>()
            };
            assert_eq!(edits(&warm), edits(&cold), "{writer:?}");
        }
        pool = warm.into_pooled_assignment();
        let state = pool.as_deref_mut().unwrap().as_mut().unwrap();

        // Derive the occupied coordinates from the literal rows, not the hooks.
        let occupied = workers
            .iter()
            .zip(slots)
            .filter_map(|(&worker, slot)| worker.zip(slot))
            .collect::<BTreeSet<_>>();
        let mut values = BTreeMap::new();
        let mut sequences = BTreeMap::new();
        for &(value, sequence) in &occupied {
            *values.entry(value).or_insert(0) += 1;
            *sequences.entry(sequence).or_insert(0) += 1;
        }
        let axes = state.axes.as_ref().expect("value families open the axes");
        assert_eq!(axes.values, values, "{writer:?}");
        assert_eq!(axes.sequences, sequences, "{writer:?}");
        if matches!(writer, Writer::RejectedTrials) {
            assert_eq!(axes.updates, updates, "rollback reached the index");
        }
        updates = axes.updates;
        let rebuilt = ScalarAssignmentState::new(binding, plan);
        assert_eq!(state.index_snapshot(), rebuilt.index_snapshot());

        let index =
            AssignedValueSequenceIndex::build(state, options, &mut || false, &mut ()).unwrap();
        for (axis, counts) in [(&index.values, values), (&index.sequence_keys, sequences)] {
            let mut keys = counts.into_keys().collect::<Vec<_>>();
            assert_eq!(axis.canonical(), keys, "{writer:?}");
            let offset = options.entity_offset % keys.len();
            keys.rotate_left(offset);
            assert!(axis.iter().copied().eq(keys), "{writer:?}");
        }
        state.finish_step(Some(index));
    }
}
