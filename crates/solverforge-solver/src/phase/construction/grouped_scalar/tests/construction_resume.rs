/* Required construction carried across placements.

The placement cursor keeps its assignment state and row order from one
placement to the next, so a construction reads each row's domain a bounded
number of times instead of once per placement. Required rows take free
values in a direct pass, with the value degrees that pass started with,
before an augmenting pass rematches rows for the rest. */

use std::cell::Cell;

use super::*;

thread_local! {
    static DOMAIN_READS: Cell<usize> = const { Cell::new(0) };
}

fn counted_candidates(plan: &AssignmentPlan, entity: usize, _: usize) -> &[usize] {
    DOMAIN_READS.with(|reads| reads.set(reads.get() + 1));
    &plan.candidates[entity]
}

fn first_fit() -> ConstructionHeuristicConfig {
    ConstructionHeuristicConfig {
        construction_heuristic_type: ConstructionHeuristicType::FirstFit,
        construction_obligation: ConstructionObligation::AssignWhenCandidateExists,
        ..ConstructionHeuristicConfig::default()
    }
}

fn construct(group: ScalarGroupBinding<AssignmentPlan>, input: AssignmentPlan) -> AssignmentPlan {
    let descriptor = descriptor();
    let bindings = collect_bindings(&descriptor)
        .into_iter()
        .map(ResolvedVariableBinding::new)
        .collect();
    let director = ScoreDirector::simple(input, descriptor, |plan, _| plan.assignments.len());
    let mut scope = SolverScope::new(director);
    let mut phase = build_scalar_group_construction(Some(&first_fit()), 0, group, bindings, true);
    phase.solve(&mut scope);
    scope.working_solution().clone()
}

#[test]
fn required_construction_reads_each_domain_a_bounded_number_of_times() {
    let reads_for = |rows: usize| {
        let group = assignment_group_with_candidate_values(
            &descriptor(),
            ScalarGroupLimits::new(),
            counted_candidates,
        );
        let input = AssignmentPlan {
            score: None,
            assignments: vec![None; rows],
            candidates: (0..rows).map(|entity| vec![entity]).collect(),
            pinned_assignment: None,
        };
        DOMAIN_READS.with(|reads| reads.set(0));
        let solved = construct(group, input);
        assert!(solved.assignments.iter().all(Option::is_some));
        DOMAIN_READS.with(Cell::get)
    };
    let small = reads_for(256);
    let large = reads_for(1024);
    assert!(
        large <= small * 5,
        "domain reads grew from {small} at 256 rows to {large} at 1024 rows"
    );
}

#[test]
fn required_rows_take_a_free_value_before_a_rematch() {
    let group = assignment_group(&descriptor(), ScalarGroupLimits::new());
    let solved = construct(
        group,
        AssignmentPlan {
            score: None,
            // Row 1 lists the occupied value first; moving row 0 to value 2
            // would free it, but value 1 is free already.
            assignments: vec![Some(0), None],
            candidates: vec![vec![0, 2], vec![0, 1]],
            pinned_assignment: None,
        },
    );
    assert_eq!(solved.assignments, vec![Some(0), Some(1)]);
}

#[test]
fn direct_pass_orders_values_by_the_degrees_it_started_with() {
    let group = assignment_group(&descriptor(), ScalarGroupLimits::new());
    let solved = construct(
        group,
        AssignmentPlan {
            score: None,
            // Values 0 and 1 are listed once, value 2 three times and values
            // 3 and 4 twice. Rows 0 and 1 take their scarcer value, so row 2
            // ranks value 3 (two rows) before value 2 (three rows) and row 3
            // then takes value 4. Recounting value 2 once rows 0 and 1 hold
            // values would hand row 2 value 2 and row 3 value 3.
            assignments: vec![None; 4],
            candidates: vec![vec![0, 2], vec![1, 2], vec![2, 3], vec![3, 4]],
            pinned_assignment: None,
        },
    );
    assert_eq!(solved.assignments, vec![Some(0), Some(1), Some(3), Some(4)]);
}
