use super::*;
use crate::phase::construction::grouped_scalar::assignment_family::AssignmentFamilyCursor;
use crate::stats::choice::{Cost, Observe};
use std::cell::Cell;

thread_local! {
    static EDGES: Cell<usize> = const { Cell::new(0) };
}

#[derive(Clone, Debug)]
struct Firing {
    kiln: Option<usize>,
    slot: usize,
    glaze: usize,
    sealed: bool,
    kilns: &'static [usize],
}

#[derive(Clone, Debug)]
struct Pottery {
    firings: Vec<Firing>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Pottery {
    type Score = SoftScore;
    const HAS_PINNED_ENTITIES: bool = true;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }

    fn is_entity_pinned(&self, _: usize, row: usize) -> bool {
        self.firings[row].sealed
    }
}

fn firing(kiln: usize, slot: usize, glaze: usize, kilns: &'static [usize]) -> Firing {
    Firing {
        kiln: Some(kiln),
        slot,
        glaze,
        sealed: false,
        kilns,
    }
}

// Each kiln fires one load per slot, and consecutive loads share a glaze.
fn kilns() -> ScalarAssignmentBinding<Pottery> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Firing",
        |plan: &Pottery| plan.firings.len(),
        "kiln",
        |plan, row, _| plan.firings[row].kiln,
        |plan, row, _, kiln| plan.firings[row].kiln = kiln,
        ValueSource::EntitySlice {
            values_for_entity: |plan: &Pottery, row, _| plan.firings[row].kilns,
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("firings", ScalarTarget::from_descriptor_index(0, "kiln"))
            .with_required_entity(|_: &Pottery, _| true)
            .with_capacity_key(|plan, row, kiln| Some(plan.firings[row].slot * 8 + kiln))
            .with_sequence_key(|plan, row, _| Some(plan.firings[row].slot))
            .with_assignment_rule(|plan, left, _, right, _| {
                EDGES.set(EDGES.get() + 1);
                plan.firings[left].glaze == plan.firings[right].glaze
            });
    let ScalarGroupBindingKind::Assignment(group) =
        ScalarGroupBinding::bind(declaration, &[slot]).kind
    else {
        panic!()
    };
    group
}

#[derive(Default)]
struct Meter(Cost);

impl Observe for Meter {
    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.0)
    }
}

#[test]
fn a_kiln_blocked_by_its_neighbor_does_not_hide_the_scarcer_repair() {
    let group = kilns();
    let mut plan = Pottery {
        firings: vec![
            firing(0, 0, 0, &[0, 1, 2]),
            // Kiln 2 is empty at slot 4, but its next load uses another glaze.
            firing(0, 4, 0, &[0, 2]),
            firing(0, 8, 0, &[0, 1]),
            firing(2, 5, 1, &[2]),
            firing(0, 12, 0, &[0, 2]),
        ],
        score: None,
    };
    // A sealed firing cannot supply kiln 2 either.
    plan.firings[4].sealed = true;
    let state = ScalarAssignmentState::new(&group, &plan);
    let mut work = Meter::default();
    let support = available_support(
        &group,
        &plan,
        &state,
        &[0, 1, 2, 3],
        None,
        &mut work,
        &mut || false,
    )
    .unwrap();
    assert_eq!(support, [(1, 2), (2, 1)].into_iter().collect());
    // Four rows, four alternatives and the single incompatible edge.
    assert_eq!(work.0.probes, 9);

    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 64, 0);
    let drain = |guided| {
        let mut state = ScalarAssignmentState::new(&group, &plan);
        state.guide_penalties = guided;
        let AssignmentFamilyCursor::EntityValues(mut cursor) =
            AssignmentFamilyCursor::reassignment(
                &group,
                &plan,
                &mut state,
                options,
                &mut (),
                &mut || false,
            )
            .unwrap()
        else {
            panic!()
        };
        let mut moves = Vec::new();
        while let Some(mov) = cursor.next(&group, &plan, &mut state, &mut Vec::new(), &mut || false)
        {
            let [edit] = mov.edits() else {
                panic!("every repair here is a single arrival")
            };
            // Dispatch discards sealed proposals from the ordinary order.
            if !plan.firings[edit.entity_index].sealed {
                moves.push((edit.entity_index, edit.to_value.unwrap()));
            }
        }
        moves
    };
    assert_eq!(drain(true), [(0, 2), (0, 1), (2, 1)]);
    assert_eq!(drain(false), [(0, 1), (0, 2), (2, 1)]);
}

#[test]
fn adjacent_departures_can_repair_a_pinned_boundary_without_both_being_direct_support() {
    let group = kilns();
    let mut plan = Pottery {
        firings: vec![
            firing(0, 0, 0, &[0, 1, 2]),
            firing(0, 4, 1, &[0, 2]),
            firing(0, 5, 1, &[0, 3]),
            firing(0, 4, 0, &[0]),
            firing(0, 8, 0, &[0, 1]),
        ],
        score: None,
    };
    plan.firings[3].sealed = true;
    let mut state = ScalarAssignmentState::new(&group, &plan);
    // Moving row 1 alone frees capacity but leaves the sealed load next to
    // an incompatible glaze. Moving row 2 as well removes that edge.
    let pair = [(1, Some(2)), (2, Some(3))];
    assert!(!state.assignment_feasible_after_edits(&group, &plan, &pair[..1]));
    assert!(state.assignment_feasible_after_edits(&group, &plan, &pair));
    let support = available_support(
        &group,
        &plan,
        &state,
        &[0, 1, 2, 4],
        None,
        &mut (),
        &mut || false,
    )
    .unwrap();
    assert_eq!(support, [(1, 2), (2, 1), (3, 1)].into_iter().collect());

    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 64, 0);
    for (guided, expected) in [(true, [2, 1]), (false, [1, 2])] {
        state.guide_penalties = guided;
        let AssignmentFamilyCursor::EntityValues(mut cursor) =
            AssignmentFamilyCursor::reassignment(
                &group,
                &plan,
                &mut state,
                options,
                &mut (),
                &mut || false,
            )
            .unwrap()
        else {
            panic!()
        };
        let mut order = Vec::new();
        while let Some(mov) = cursor.next(&group, &plan, &mut state, &mut Vec::new(), &mut || false)
        {
            let [edit] = mov.edits() else {
                panic!("all target kilns are empty")
            };
            if edit.entity_index == 0 {
                order.push(edit.to_value.unwrap());
            }
        }
        assert_eq!(order, expected);
    }
}

#[test]
fn dense_departure_scan_cancels_and_retries_without_counting_the_departing_load() {
    let group = kilns();
    let mut firings = vec![firing(0, 4, 1, &[0, 2]), firing(0, 4, 0, &[0])];
    firings[1].sealed = true;
    firings.extend((0..3 * N).map(|_| firing(0, 5, 0, &[0])));
    let plan = Pottery {
        firings,
        score: None,
    };
    let state = ScalarAssignmentState::new(&group, &plan);
    EDGES.set(0);
    assert!(
        available_support(&group, &plan, &state, &[0], None, &mut (), &mut || EDGES
            .get()
            != 0)
        .is_none()
    );
    assert_eq!(EDGES.get(), N - 1);
    EDGES.set(0);
    let support =
        available_support(&group, &plan, &state, &[0], None, &mut (), &mut || false).unwrap();
    assert_eq!(support, [(2, 1)].into_iter().collect());
    assert_eq!(EDGES.get(), 3 * N);
}

#[test]
fn dense_neighbor_scan_stops_without_partial_support_and_retries() {
    let group = kilns();
    let mut firings = vec![firing(0, 4, 0, &[0, 2])];
    firings.extend((0..3 * N).map(|_| firing(2, 5, 0, &[2])));
    let plan = Pottery {
        firings,
        score: None,
    };
    let state = ScalarAssignmentState::new(&group, &plan);
    EDGES.set(0);
    assert!(
        available_support(&group, &plan, &state, &[0], None, &mut (), &mut || {
            EDGES.get() != 0
        })
        .is_none()
    );
    assert_eq!(EDGES.get(), N - 1);
    EDGES.set(0);
    let support =
        available_support(&group, &plan, &state, &[0], None, &mut (), &mut || false).unwrap();
    assert_eq!(support, [(2, 1)].into_iter().collect());
    assert_eq!(EDGES.get(), 3 * N);
}
