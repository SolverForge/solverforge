use super::{ScalarAssignmentBinding, ScalarAssignmentState};
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::control::GENERATION_POLL_INTERVAL as CHUNK;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::ScalarGroup;
use crate::stats::choice::{Cost, Observe};

type Plan = Vec<Option<usize>>;

fn binding() -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.len(),
        "value",
        |plan, row, _| plan[row],
        |plan, row, _, value| plan[row] = value,
        ValueSource::CountableRange { from: 0, to: 2 },
        true,
    );
    let group =
        ScalarGroup::assignment("pressure", ScalarTarget::from_descriptor_index(0, "value"))
            .with_entity_order(|_, row| (row % 3) as i64);
    let mut groups = bind_scalar_groups(vec![group], &[slot]);
    let ScalarGroupBindingKind::Assignment(binding) = groups.remove(0).kind else {
        panic!("expected assignment binding");
    };
    binding
}

#[derive(Default)]
struct Work {
    cost: Cost,
    polls: usize,
    cancel: usize,
}

impl Observe for Work {
    fn stopped(&mut self) -> bool {
        self.polls += 1;
        self.polls == self.cancel
    }

    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.cost)
    }
}

#[test]
fn assigned_pressure_interrupts_sort_and_drain_without_losing_scratch() {
    let group = binding();
    let plan = vec![Some(0); 4 * CHUNK];
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut full = Work::default();
    let rows = state
        .assigned_by_pressure(&group, &plan, false, &mut full, &mut || false)
        .unwrap();
    let expected: Vec<_> = (0..3).flat_map(|i| (i..plan.len()).step_by(3)).collect();
    assert_eq!(rows, expected);
    let keys_ptr = state.pressure_keys.as_ptr();
    let rows_ptr = rows.as_ptr();
    state.recycle_pressure(rows);

    // Four key chunks, the pre-sort check, then two polls inside the sort.
    let mut partial = Work {
        cancel: 7,
        ..Work::default()
    };
    assert!(state
        .assigned_by_pressure(&group, &plan, false, &mut partial, &mut || false)
        .is_none());
    let mut keys: Vec<_> = (0..plan.len()).map(|row| (row % 3, row)).collect();
    let mut comparisons = 0;
    let mut sort_polls = 0;
    let result = crate::phase::control::sort_observed(
        &mut keys,
        |a, b| {
            comparisons += 1;
            a.cmp(b)
        },
        || {
            sort_polls += 1;
            sort_polls == 2
        },
    );
    assert!(result.is_none());
    assert!(comparisons > 0 && comparisons < full.cost.comparisons);
    assert_eq!(partial.cost.comparisons, comparisons);

    // The final poll precedes the last chunk of the drain.
    let mut drain = Work::default();
    let mut polls = 0;
    assert!(state
        .assigned_by_pressure(&group, &plan, false, &mut drain, &mut || {
            polls += 1;
            polls == full.polls
        })
        .is_none());
    assert_eq!(drain.cost.comparisons, full.cost.comparisons);
    assert_eq!(state.pressure_rows.len(), 1);
    assert!(state.pressure_rows[0].is_empty());
    assert_eq!(state.pressure_rows[0].as_ptr(), rows_ptr);

    let rows = state
        .assigned_by_pressure(&group, &plan, false, &mut (), &mut || false)
        .unwrap();
    assert_eq!(rows, expected);
    assert_eq!(rows.as_ptr(), rows_ptr);
    assert_eq!(state.pressure_keys.as_ptr(), keys_ptr);
}
