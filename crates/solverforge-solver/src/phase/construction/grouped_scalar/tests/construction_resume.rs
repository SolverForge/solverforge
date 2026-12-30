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
    heuristic(ConstructionHeuristicType::FirstFit)
}

fn heuristic(kind: ConstructionHeuristicType) -> ConstructionHeuristicConfig {
    ConstructionHeuristicConfig {
        construction_heuristic_type: kind,
        construction_obligation: ConstructionObligation::AssignWhenCandidateExists,
        ..ConstructionHeuristicConfig::default()
    }
}

fn construct(group: ScalarGroupBinding<AssignmentPlan>, input: AssignmentPlan) -> AssignmentPlan {
    construct_with(&first_fit(), group, input)
}

fn construct_with(
    config: &ConstructionHeuristicConfig,
    group: ScalarGroupBinding<AssignmentPlan>,
    input: AssignmentPlan,
) -> AssignmentPlan {
    construct_ranked(config, group, input, false)
}

fn construct_ranked(
    config: &ConstructionHeuristicConfig,
    group: ScalarGroupBinding<AssignmentPlan>,
    input: AssignmentPlan,
    rank_support: bool,
) -> AssignmentPlan {
    let descriptor = descriptor();
    let bindings: Vec<_> = collect_bindings(&descriptor)
        .into_iter()
        .map(ResolvedVariableBinding::new)
        .collect();
    let director = ScoreDirector::simple(input, descriptor, |plan, _| plan.assignments.len());
    let mut scope = SolverScope::new(director);
    let mut phase =
        build_scalar_group_construction(Some(config), 0, &group, &bindings, true, rank_support);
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
    for adaptive in [false, true] {
        let group = assignment_group(&descriptor(), ScalarGroupLimits::new());
        let solved = construct_ranked(
            &first_fit(),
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
            adaptive,
        );
        assert_eq!(solved.assignments, vec![Some(0), Some(1), Some(3), Some(4)]);
    }
}

/* Required while unassigned: the predicate reads the row's own value, so a
row reads as optional the moment a placement assigns it. */
fn required_while_unassigned(plan: &AssignmentPlan, entity: usize) -> bool {
    plan.assignments[entity].is_none()
}

#[test]
fn a_placed_row_stays_required_for_the_rest_of_construction() {
    for kind in [
        ConstructionHeuristicType::FirstFit,
        ConstructionHeuristicType::CheapestInsertion,
    ] {
        let group = assignment_group_with_required(
            &descriptor(),
            ScalarGroupLimits::new(),
            candidates,
            required_while_unassigned,
        );
        let solved = construct_with(
            &heuristic(kind),
            group,
            AssignmentPlan {
                score: None,
                // Were row 0 optional once placed on value 0, row 1 would
                // displace it rather than take free value 1, and the rows
                // would trade value 0 forever.
                assignments: vec![None, None],
                candidates: vec![vec![0, 1], vec![0, 1]],
                pinned_assignment: None,
            },
        );
        assert_eq!(solved.assignments, vec![Some(0), Some(1)], "{kind:?}");
    }
}

#[test]
fn construction_ends_when_required_rows_outnumber_their_values() {
    let group = assignment_group_with_required(
        &descriptor(),
        ScalarGroupLimits::new(),
        candidates,
        required_while_unassigned,
    );
    let solved = construct(
        group,
        AssignmentPlan {
            score: None,
            // One value for two required rows: the first row keeps it and
            // the second stays unassigned for the completion gate to report.
            assignments: vec![None, None],
            candidates: vec![vec![0], vec![0]],
            pinned_assignment: None,
        },
    );
    assert_eq!(solved.assignments, vec![Some(0), None]);
}
#[test]
fn support_and_degree_read_each_provider_once_per_required_row() {
    let group = assignment_group_with_candidate_values(
        &descriptor(),
        ScalarGroupLimits::new(),
        counted_candidates,
    );
    let binding = group.assignment().unwrap();
    let input = AssignmentPlan {
        score: None,
        assignments: vec![None; 32],
        candidates: vec![vec![0, 0, 1, 2]; 32],
        pinned_assignment: None,
    };
    let mut state = ScalarAssignmentState::new(binding, &input);
    let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    options.rank_support = true;
    DOMAIN_READS.set(0);
    super::super::assignment_family::AssignmentFamilyCursor::required_entity_values(
        binding,
        &input,
        &mut state,
        options,
        &mut || false,
    )
    .unwrap();
    // The fixture registers the counter for both the candidate and legal slices.
    assert_eq!(DOMAIN_READS.get(), 2 * input.assignments.len());
}

#[test]
fn scarce_entity_not_starved() {
    let b = assignment_binding(&descriptor(), ScalarGroupLimits::new());
    let input = AssignmentPlan {
        score: None,
        assignments: vec![None, None, Some(2), Some(3)],
        candidates: vec![vec![0, 1], vec![0, 2, 3], vec![2], vec![3]],
        pinned_assignment: None,
    };
    let mut opts = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    opts.rank_support = true;
    let mut cursor = super::super::assignment_stream::ScalarAssignmentMoveCursor::required(
        &b,
        &input,
        opts,
        Vec::new(),
    );
    let first = cursor
        .next_move_with_control(&b, &input, &mut || false)
        .unwrap();
    assert_eq!(first.edits()[0].entity_index, 1);
}
#[test]
fn late_domain_opens_after_commit() {
    let group = assignment_group_with_candidate_values(
        &descriptor(),
        ScalarGroupLimits::new(),
        |p, row, _| {
            if row == 0 && p.assignments[1].is_none() {
                &[]
            } else {
                &p.candidates[row]
            }
        },
    );
    let solved = construct(
        group,
        AssignmentPlan {
            score: None,
            assignments: vec![None, None],
            candidates: vec![vec![0], vec![1]],
            pinned_assignment: None,
        },
    );
    assert_eq!(solved.assignments, [Some(0), Some(1)]);
}
#[test]
fn interrupted_construction_reports_truth() {
    for (rank_support, steps, expected) in [
        (true, 0, [None, None]),
        (false, 1, [Some(1), None]),
        (true, 1, [None, Some(0)]),
    ] {
        let input = AssignmentPlan {
            score: None,
            assignments: vec![None, None, Some(2), Some(3)],
            candidates: vec![vec![0, 1], vec![0, 2, 3], vec![2], vec![3]],
            pinned_assignment: None,
        };
        let desc = descriptor();
        let group = assignment_group(&desc, ScalarGroupLimits::new());
        let bindings: Vec<_> = collect_bindings(&desc)
            .into_iter()
            .map(ResolvedVariableBinding::new)
            .collect();
        let director = ScoreDirector::simple(input, desc, |p, _| p.assignments.len());
        let mut scope = SolverScope::new(director);
        scope.start_solving();
        scope.inphase_step_count_limit = Some(steps);
        let mut phase = build_scalar_group_construction(
            Some(&first_fit()),
            0,
            &group,
            &bindings,
            true,
            rank_support,
        );
        phase.solve(&mut scope);
        assert_eq!(scope.working_solution().assignments[..2], expected);
        assert_eq!(
            scope.terminal_reason(),
            crate::manager::SolverTerminalReason::TerminatedByConfig
        );

        let fresh = AssignmentPlan {
            score: None,
            assignments: vec![None, None],
            candidates: vec![vec![1], vec![0]],
            pinned_assignment: None,
        };
        let director = ScoreDirector::simple(fresh, descriptor(), |p, _| p.assignments.len());
        let mut rebound = SolverScope::new(director);
        let mut retry = build_scalar_group_construction(
            Some(&first_fit()),
            0,
            &group,
            &bindings,
            true,
            rank_support,
        );
        retry.solve(&mut rebound);
        assert_eq!(rebound.working_solution().assignments, [Some(1), Some(0)]);
    }
}
#[test]
fn a_committed_assignment_can_make_an_untouched_row_urgent() {
    for adaptive in [false, true] {
        let desc = descriptor();
        let group =
            assignment_group_with_candidate_values(&desc, ScalarGroupLimits::new(), |p, row, _| {
                if row == 2 && p.assignments[0].is_some() {
                    &p.candidates[row][..1]
                } else {
                    &p.candidates[row]
                }
            });
        let input = AssignmentPlan {
            score: None,
            assignments: vec![None; 3],
            candidates: vec![vec![0], vec![1, 2], vec![1, 2, 3]],
            pinned_assignment: None,
        };
        let bindings: Vec<_> = collect_bindings(&desc)
            .into_iter()
            .map(ResolvedVariableBinding::new)
            .collect();
        let director = ScoreDirector::simple(input, desc, |p, _| p.assignments.len());
        let mut scope = SolverScope::new(director);
        scope.start_solving();
        scope.inphase_step_count_limit = Some(2);
        let mut phase = build_scalar_group_construction(
            Some(&first_fit()),
            0,
            &group,
            &bindings,
            true,
            adaptive,
        );
        phase.solve(&mut scope);
        let rows = &scope.working_solution().assignments;
        assert_eq!(rows[0], Some(0));
        assert_eq!(rows[1].is_none(), adaptive);
        assert_eq!(rows[2], adaptive.then_some(1));
    }
}

#[test]
fn rematch_does_not_read_a_retired_domain_before_adaptive_reranking() {
    use super::super::assignment_stream::{ResumeScratch, ScalarAssignmentMoveCursor};
    let binding = assignment_binding_with_candidate_values(
        &descriptor(),
        ScalarGroupLimits::new(),
        counted_candidates,
    );
    for adaptive in [false, true] {
        let mut input = AssignmentPlan {
            score: None,
            assignments: vec![Some(0), None],
            candidates: vec![vec![0, 1], vec![0]],
            pinned_assignment: None,
        };
        let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
        options.rank_support = adaptive;
        let mut cursor =
            ScalarAssignmentMoveCursor::required(&binding, &input, options, Vec::new());
        let rematch = cursor
            .next_move_with_control(&binding, &input, &mut || false)
            .unwrap();
        assert_eq!(rematch.edits().len(), 2);
        for edit in rematch.edits() {
            input.assignments[edit.entity_index] = edit.to_value;
        }
        assert_eq!(input.assignments, [Some(1), Some(0)]);
        DOMAIN_READS.set(0);
        assert!(cursor.resume_after_placement(
            &binding,
            &input,
            &[0, 1],
            1,
            &mut ResumeScratch::default()
        ));
        assert_eq!(DOMAIN_READS.get(), usize::from(!adaptive));
        assert!(cursor
            .next_move_with_control(&binding, &input, &mut || false)
            .is_none());
    }
}

#[test]
fn flexible_rows_rank_by_live_support_only_in_adaptive_construction() {
    use super::super::assignment_stream::{ResumeScratch, ScalarAssignmentMoveCursor};
    let binding = assignment_binding(&descriptor(), ScalarGroupLimits::new());
    for adaptive in [false, true] {
        let mut input = AssignmentPlan {
            score: None,
            assignments: vec![None, None, Some(5), Some(6), None],
            candidates: vec![
                vec![0, 1, 2],
                vec![3, 4, 5, 6, 7],
                vec![5],
                vec![6],
                vec![7],
            ],
            pinned_assignment: None,
        };
        let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
        options.rank_support = adaptive;
        let mut cursor =
            ScalarAssignmentMoveCursor::required(&binding, &input, options, Vec::new());
        let first = cursor
            .next_move_with_control(&binding, &input, &mut || false)
            .unwrap();
        assert_eq!(first.edits()[0].entity_index, 4);
        input.assignments[4] = first.edits()[0].to_value;
        assert!(cursor.resume_after_placement(
            &binding,
            &input,
            &[4],
            4,
            &mut ResumeScratch::default()
        ));
        // Both rows started with three free values. Only row 1 lost one.
        let next = cursor
            .next_move_with_control(&binding, &input, &mut || false)
            .unwrap();
        assert_eq!(next.edits()[0].entity_index, usize::from(adaptive));
    }
}
