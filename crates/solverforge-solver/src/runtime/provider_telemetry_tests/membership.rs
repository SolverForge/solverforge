use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::planning::ScalarGroup;
use solverforge_config::{
    GroupedScalarMoveSelectorConfig, MoveThreadCount, SearchPolicy, UnionMoveSelectorConfig,
    UnionSelectionOrder,
};

fn spread(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
    if plan.workers[0] != Some(0) {
        return vec![];
    }
    let worker = ScalarTarget::from_descriptor_index(0, "worker");
    vec![RepairCandidate::new(
        "spread",
        vec![worker.set(0, Some(1)), worker.set(1, Some(2))],
    )]
}

#[derive(Clone, Copy, Debug)]
enum Writer {
    Scalar,
    Provider,
    Group,
}

fn compile_input(
    writer: Writer,
    validate_all: bool,
    threads: MoveThreadCount,
) -> (SolverConfig, SearchContext<Shifts, usize, Meter, Meter>) {
    let mut cfg = config();
    cfg.search_policy = Some(SearchPolicy::Adaptive);
    cfg.move_thread_count = threads;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.termination.as_mut().unwrap().step_count_limit = Some(2);
    let group = MoveSelectorConfig::GroupedScalarMoveSelector(GroupedScalarMoveSelectorConfig {
        selection_order: Some(SelectionOrder::Random),
        selection_metric: None,
        group_name: "assignment".into(),
        value_candidate_limit: None,
        max_moves_per_step: Some(1),
        require_hard_improvement: false,
    });
    let first = match writer {
        Writer::Provider => Some(branch("spread")),
        Writer::Group => None,
        Writer::Scalar => Some(MoveSelectorConfig::ChangeMoveSelector(Default::default())),
    };
    phase.move_selector = Some(if let Some(first) = first {
        MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
            selection_order: Some(UnionSelectionOrder::Sequential),
            selectors: vec![first, group],
            ..Default::default()
        })
    } else {
        group
    });
    let slot = shift_slot().with_candidate_values(|plan, _, _| &plan.candidates);
    let mut declaration = ScalarGroup::assignment(
        "assignment",
        ScalarTarget::from_descriptor_index(0, "worker"),
    );
    if validate_all {
        declaration = declaration.with_required_entity(|_: &Shifts, _| false);
    }
    let groups = bind_scalar_groups(vec![declaration], &[slot]);
    let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)])
        .with_scalar_groups(groups)
        .with_conflict_repairs(vec![ConflictRepair::new("spread", spread)]);
    let context: SearchContext<Shifts, usize, Meter, Meter> =
        SearchContext::new(descriptor(), model, Some(7)).unwrap();
    (cfg, context)
}

#[test]
fn other_writers_cannot_target_assignment_owned_slots() {
    for (writer, reason) in [
        (Writer::Scalar, "is assignment-owned"),
        (Writer::Provider, "no scalar planning slot matches"),
    ] {
        let (mut cfg, context) = compile_input(writer, false, MoveThreadCount::None);
        let error = CompiledRuntimeRunner::compile(&mut cfg, context)
            .expect_err("grouped slot is excluded");
        assert!(error.to_string().contains(reason), "{error}");
    }
}

fn run(
    writer: Writer,
    validate_all: bool,
    threads: MoveThreadCount,
) -> (Vec<Option<usize>>, crate::stats::choice::WorkReport) {
    let (mut cfg, context) = compile_input(writer, validate_all, threads);
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 18])).with_seed(7);
    enable_work_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    (
        scope.working_solution().workers.clone(),
        scope
            .stats()
            .snapshot()
            .candidate_trace
            .unwrap()
            .choices
            .remove(0),
    )
}

#[test]
fn compiled_membership_writers_match_full_validation() {
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let (rows, sparse) = run(Writer::Group, false, threads.clone());
        let (expected, full) = run(Writer::Group, true, threads);
        assert_eq!(rows, expected);
        assert_eq!(sparse.consumed, full.consumed);
        assert_eq!(sparse.commits, 2);
        let grouped = |report: &crate::stats::choice::WorkReport| {
            report.nodes.iter().find(|row| row.len() > 2).unwrap()[0]
                .work
                .index_rows
        };
        assert_eq!(grouped(&full), 36);
        assert_eq!(grouped(&sparse), 19);
    }
}
