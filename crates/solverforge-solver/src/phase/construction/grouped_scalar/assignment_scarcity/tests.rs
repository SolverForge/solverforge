use super::super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::super::assignment_stream::Probes;
use super::*;
use crate::builder::{ScalarGroupBinding, ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;

mod available;
mod edges;

#[test]
fn interrupted_compaction_keeps_the_next_unassigned_row_on_either_side_of_the_cursor() {
    let group = binding(ValueSource::EntitySlice {
        values_for_entity: |plan: &Plan, row, _| &plan.legal[row],
    });
    let plan = Plan {
        candidates: vec![vec![]; 3 * N],
        legal: vec![vec![0]; 3 * N],
        ..Plan::default()
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    for row in (0..3 * N).step_by(2) {
        state.set_value(&group, &plan, row, Some(0));
    }
    for cutoff in [1, 2] {
        let mut rows: Vec<_> = (0..3 * N).collect();
        let boundary = N + 3;
        let mut cursor = boundary;
        let mut polls = 0;
        assert!(retain_unassigned(&mut rows, &mut cursor, &state, &mut || {
            polls += 1;
            polls == cutoff
        })
        .is_none());
        retain_unassigned(&mut rows, &mut cursor, &state, &mut || false).unwrap();
        assert!(rows.iter().copied().eq((1..3 * N).step_by(2)));
        assert_eq!(rows[cursor], boundary);
    }
}

const N: usize = GENERATION_POLL_INTERVAL;

#[derive(Clone, Debug, Default)]
struct Plan {
    score: Option<SoftScore>,
    candidates: Vec<Vec<usize>>,
    legal: Vec<Vec<usize>>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

fn binding(source: ValueSource<Plan>) -> ScalarAssignmentBinding<Plan> {
    let mut slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.candidates.len(),
        "value",
        |_, _, _| None,
        |_, _, _, _| unreachable!(),
        source,
        true,
    );
    if matches!(source, ValueSource::EntitySlice { .. }) {
        slot = slot.with_candidate_values(|plan, row, _| &plan.candidates[row]);
    }
    let declaration =
        ScalarGroup::assignment("rows", ScalarTarget::from_descriptor_index(0, "value"))
            .with_required_entity(|_, _| true)
            .with_entity_order(|_, row| -(row as i64))
            .with_value_order(|_, _, _| panic!("degree and support never rank by value priority"));
    let ScalarGroupBindingKind::Assignment(group) =
        ScalarGroupBinding::bind(declaration, &[slot]).kind
    else {
        panic!()
    };
    group
}

#[derive(Default)]
struct Control {
    probes: usize,
    polls: usize,
    cancel: usize,
}

impl Discovery for Control {
    fn poll(&mut self) -> bool {
        self.polls += 1;
        self.polls == self.cancel
    }

    fn probes(&mut self) -> Probes<'_> {
        Probes::default()
    }

    fn probe(&mut self) {
        self.probes += 1;
    }
}

#[test]
fn provider_prefix_counts_duplicate_edges_but_only_distinct_legal_support() {
    let group = binding(ValueSource::EntitySlice {
        values_for_entity: |plan, row, _| &plan.legal[row],
    });
    let plan = Plan {
        candidates: vec![vec![4, 9, 4, 1], vec![7, 2], vec![9], vec![3]],
        legal: vec![vec![1, 4], vec![2, 7], vec![], vec![3]],
        ..Plan::default()
    };
    let state = ScalarAssignmentState::new(&group, &plan);
    let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    options.value_candidate_limit = Some(3);
    options.rank_support = true;
    let mut control = Control::default();
    let mut degrees = FastMap::default();
    let rows = required_entities_by_scarcity(
        &group,
        &plan,
        &state,
        options,
        Some(&mut degrees),
        &mut control,
    )
    .unwrap();
    assert_eq!(rows, [3, 0, 1, 2]);
    assert_eq!(control.probes, 8);
    assert_eq!(degrees.len(), 5);
    assert_eq!(degrees[&4], 2);
    assert_eq!(degrees[&9], 2);
    assert!(!degrees.contains_key(&1));
    assert_eq!(
        required_value_degrees(&group, &plan, &rows, Some(3), &mut control).unwrap(),
        degrees
    );
    assert_eq!(control.probes, 12);
    options.rank_support = false;
    assert_eq!(
        required_entities_by_scarcity(&group, &plan, &state, options, None, &mut control).unwrap(),
        [3, 2, 1, 0]
    );
    assert_eq!(control.probes, 16);
}

#[test]
fn huge_range_stops_without_materializing_the_remaining_values() {
    let group = binding(ValueSource::CountableRange {
        from: 7,
        to: usize::MAX,
    });
    let plan = Plan {
        candidates: vec![vec![]],
        ..Plan::default()
    };
    let state = ScalarAssignmentState::new(&group, &plan);
    let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    let mut control = Control {
        cancel: 2,
        ..Control::default()
    };
    assert!(required_value_degrees(&group, &plan, &[0], None, &mut control).is_none());
    let mut degrees = FastMap::default();
    let mut control = Control {
        cancel: 3,
        ..Control::default()
    };
    assert!(required_entities_by_scarcity(
        &group,
        &plan,
        &state,
        options,
        Some(&mut degrees),
        &mut control
    )
    .is_none());
    assert_eq!(degrees.len(), N);
    assert_eq!(degrees[&7], 1);
    options.rank_support = true;
    let mut control = Control {
        cancel: 3,
        ..Control::default()
    };
    assert!(
        required_entities_by_scarcity(&group, &plan, &state, options, None, &mut control).is_none()
    );
    options.value_candidate_limit = Some(2);
    assert_eq!(
        required_entities_by_scarcity(&group, &plan, &state, options, None, &mut control).unwrap(),
        [0]
    );
}

#[test]
fn independent_domain_scan_and_distinct_order_are_interruptible() {
    let values = [8, 2, 8, 5];
    let mut domain = vec![1; 3 * N];
    domain.extend([8, 2]);
    let mut control = Control {
        cancel: 2,
        ..Control::default()
    };
    assert!(visit_distinct(
        &values,
        Some(&domain),
        &mut Scan::<_, N>::new(&mut control),
        |_, _, _| panic!("still checking the domain")
    )
    .is_none());
    let mut seen = Vec::new();
    visit_distinct(&values, Some(&domain), &mut control, |v, allowed, _| {
        seen.push((v, allowed));
        Some(())
    })
    .unwrap();
    assert_eq!(seen, [(2, Some(true)), (5, Some(false)), (8, Some(true))]);
    let duplicates = vec![3; 3 * N];
    let mut control = Control {
        cancel: 2,
        ..Control::default()
    };
    assert!(visit_distinct(
        &duplicates,
        Some(&duplicates),
        &mut Scan::<_, N>::new(&mut control),
        |_, _, _| unreachable!()
    )
    .is_none());
}

#[test]
fn row_order_can_stop_mid_drain_and_retry_with_the_same_ties() {
    let group = binding(ValueSource::Empty);
    let plan = Plan {
        candidates: vec![vec![]; 3 * N],
        ..Plan::default()
    };
    let state = ScalarAssignmentState::new(&group, &plan);
    let options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    let mut control = Control {
        cancel: 2 * plan.candidates.len() + 2,
        ..Control::default()
    };
    assert!(
        required_entities_by_scarcity(&group, &plan, &state, options, None, &mut control).is_none()
    );
    let rows =
        required_entities_by_scarcity(&group, &plan, &state, options, None, &mut control).unwrap();
    assert!(rows.into_iter().eq((0..plan.candidates.len()).rev()));
}
