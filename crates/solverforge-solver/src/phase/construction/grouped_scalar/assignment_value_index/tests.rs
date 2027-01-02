use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use crate::stats::choice::{Cost, Observe};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;

mod writers;

#[derive(Clone)]
struct Plan {
    start: usize,
    values: Vec<Option<usize>>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        None
    }
    fn set_score(&mut self, _: Option<SoftScore>) {}
}

#[derive(Default)]
struct Interrupt {
    poll: usize,
    at: usize,
    cost: Cost,
}

impl Observe for Interrupt {
    fn stopped(&mut self) -> bool {
        self.poll += 1;
        self.poll == self.at
    }

    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.cost)
    }
}

#[test]
fn global_sequence_rekey_during_interrupted_axis_refills_retries_from_live_membership() {
    const WIDTH: usize = GENERATION_POLL_INTERVAL + 1;
    let mut plan = Plan {
        start: 0,
        values: (0..WIDTH + 4).map(Some).collect(),
    };
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.values.len(),
        "value",
        |p, row, _| p.values[row],
        |p, row, _, value| p.values[row] = value,
        ValueSource::CountableRange {
            from: 0,
            to: WIDTH + 4,
        },
        true,
    );
    let mut groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("axes", ScalarTarget::from_descriptor_index(0, "value"))
                .with_sequence_key(|p: &Plan, row, _| {
                    (p.start..p.start + WIDTH)
                        .contains(&row)
                        .then_some(row * 2 + p.start)
                }),
        ],
        &[slot],
    );
    let ScalarGroupBindingKind::Assignment(binding) = groups.remove(0).kind else {
        unreachable!()
    };
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 8, 3);
    let mut work = Interrupt {
        at: 2,
        ..Default::default()
    };
    assert!(
        AssignedValueSequenceIndex::build(&mut state, options, &mut || false, &mut work).is_none()
    );
    assert!(state.axes.is_none());
    assert_eq!(work.cost.index_rows, GENERATION_POLL_INTERVAL as u128);
    let initial =
        AssignedValueSequenceIndex::build(&mut state, options, &mut || false, &mut ()).unwrap();
    let values = initial.values.keys.as_ptr();
    let keys = initial.sequence_keys.keys.as_ptr();
    state.finish_step(Some(initial));

    // Interrupt the value refill, the sequence refill, then publication.
    // Only the global fact changes between attempts; both axes keep their size.
    for (start, at) in [(1, 3), (2, 5), (3, 6), (4, 0)] {
        plan.start = start;
        state.refresh_rows(
            &binding,
            &plan,
            plan.values.iter().copied().enumerate(),
            false,
        );
        state.sequence_target = Some(start);
        let mut work = Interrupt {
            at,
            ..Default::default()
        };
        let result =
            AssignedValueSequenceIndex::build(&mut state, options, &mut || false, &mut work);
        assert_eq!(work.cost.index_rows, WIDTH as u128);
        if at != 0 {
            assert!(result.is_none());
            assert_eq!(work.poll, at);
            state.finish_step(None);
            continue;
        }
        let index = result.unwrap();
        assert_eq!(index.target, Some(start));
        assert_eq!(index.values.keys.as_ptr(), values);
        assert_eq!(index.sequence_keys.keys.as_ptr(), keys);
        let rows = (start + 3..start + WIDTH).chain(start..start + 3);
        assert!(index.values.iter().copied().eq(rows.clone()));
        assert!(index
            .sequence_keys
            .iter()
            .copied()
            .eq(rows.map(|row| row * 2 + start)));
    }
}
