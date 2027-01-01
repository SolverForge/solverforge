use super::*;
use crate::stats::choice::{Cost, Observe};

thread_local! {
    static VISITS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn ranked() -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.candidates.len(),
        "value",
        |_, _, _| None,
        |_, _, _, _| unreachable!(),
        ValueSource::EntitySlice {
            values_for_entity: |plan: &Plan, row, _| &plan.legal[row],
        },
        true,
    )
    .with_candidate_values(|plan, row, _| &plan.candidates[row]);
    let declaration =
        ScalarGroup::assignment("rows", ScalarTarget::from_descriptor_index(0, "value"))
            .with_value_order(|_, _, value| -(value as i64))
            .with_capacity_key(|_, _, value| {
                VISITS.with_borrow_mut(|seen| seen.push(value));
                Some(value)
            });
    let ScalarGroupBindingKind::Assignment(group) =
        ScalarGroupBinding::bind(declaration, &[slot]).kind
    else {
        panic!()
    };
    group
}

#[derive(Default)]
struct Work {
    cost: Cost,
    polls_after_probe: usize,
    cancel: bool,
}

impl Observe for Work {
    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.cost)
    }

    fn stopped(&mut self) -> bool {
        if self.cancel && self.cost.probes == 2 {
            self.polls_after_probe += 1;
        }
        self.polls_after_probe == 2
    }
}

#[test]
fn duplicate_run_and_independent_legal_scan_stop_without_partial_support() {
    let group = ranked();
    for (candidates, legal) in [(vec![4; 4 * N], vec![4]), (vec![4], vec![0; 4 * N])] {
        let plan = Plan {
            candidates: vec![candidates],
            legal: vec![legal],
            ..Plan::default()
        };
        let state = ScalarAssignmentState::new(&group, &plan);
        let mut work = Work {
            cancel: true,
            ..Work::default()
        };
        assert!(
            available_support(&group, &plan, &state, &[0], None, &mut work, &mut || false)
                .is_none()
        );
        assert_eq!(work.polls_after_probe, 2);
        assert_eq!(work.cost.probes, 2);
    }
}

#[test]
fn retry_counts_distinct_movable_rows_in_priority_order_within_prefix() {
    let group = ranked();
    let plan = Plan {
        candidates: vec![vec![4, 9, 4, 1, 7, 8], vec![4, 2, 1, 3]],
        legal: vec![vec![1, 4, 7, 8], vec![1, 2, 3, 4]],
        ..Plan::default()
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    state.set_value(&group, &plan, 0, Some(7));
    state.set_value(&group, &plan, 1, Some(1));
    let mut polls = 0;
    let mut stop = || {
        polls += 1;
        polls == 4
    };
    let rows = &[0, 1];
    assert!(available_support(&group, &plan, &state, rows, Some(5), &mut (), &mut stop).is_none());
    VISITS.with_borrow_mut(Vec::clear);
    let mut work = Work::default();
    let support =
        available_support(&group, &plan, &state, rows, Some(5), &mut work, &mut stop).unwrap();
    assert_eq!(support, [(4, 2), (3, 1), (2, 1)].into_iter().collect());
    assert_eq!(work.cost.probes, 8);
    VISITS.with_borrow(|seen| assert_eq!(seen.as_slice(), &[4, 1, 4, 3, 2]));
}
