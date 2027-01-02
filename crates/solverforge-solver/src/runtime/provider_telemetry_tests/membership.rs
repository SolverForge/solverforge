#[path = "membership/group_shadow.rs"]
mod group_shadow;

use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::planning::ScalarGroup;
use solverforge_config::{
    GroupedScalarMoveSelectorConfig, MoveThreadCount, SearchPolicy, UnionMoveSelectorConfig,
    UnionSelectionOrder,
};

#[derive(Clone, Debug)]
struct OrderedShifts {
    order: [usize; 2],
    positions: [usize; 2],
    workers: [Option<usize>; 2],
    score: Option<HardSoftScore>,
}

impl PlanningSolution for OrderedShifts {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }

    fn update_all_shadows(&mut self) {
        self.update_entity_shadows(1, 0);
    }

    fn list_shadow_elements(&self, descriptor: usize, _: usize) -> Option<(usize, &[usize])> {
        (descriptor == 1).then_some((0, &self.order))
    }

    fn update_entity_shadows(&mut self, descriptor: usize, _: usize) {
        if descriptor == 1 {
            for (position, &shift) in self.order.iter().enumerate() {
                self.positions[shift] = position;
            }
        }
    }
}

#[test]
fn list_commit_rekeys_pooled_capacity_without_changing_workers() {
    use crate::builder::selector::{AssignmentPool, GroupedScalarSelector};
    use crate::heuristic::r#move::ListSwapMove;
    use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
    use crate::stats::choice::Ledger;
    use solverforge_scoring::ScoreDirector;

    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Shift",
        |p: &OrderedShifts| p.workers.len(),
        "worker",
        |p, row, _| p.workers[row],
        |p, row, _, value| p.workers[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, row, _| if row == 0 { &[0] } else { &[1, 2, 3] },
        },
        true,
    );
    // Shift zero holds its list position. Workers 2 and 3 need positions 0 and 1.
    let declaration = ScalarGroup::assignment(
        "assignment",
        ScalarTarget::from_descriptor_index(0, "worker"),
    )
    .with_required_entity(|_: &OrderedShifts, _| true)
    .with_capacity_key(|p, row, worker| match (row, worker) {
        (0, _) => Some(p.positions[0]),
        (1, 2 | 3) => Some(worker - 2),
        _ => None,
    });
    let mut groups = bind_scalar_groups(vec![declaration], &[slot]);
    groups[0]
        .assignment_mut()
        .unwrap()
        .target_mut()
        .set_construction_binding_index(0);
    let selector = GroupedScalarSelector::new(0, None, None, false);
    let mut scope = SolverScope::new(ScoreDirector::simple_zero(OrderedShifts {
        order: [0, 1],
        positions: [usize::MAX; 2],
        workers: [Some(0), Some(1)],
        score: None,
    }));
    scope.initialize_working_solution_as_best();
    let swap = ListSwapMove::new(
        0,
        0,
        0,
        1,
        |p: &OrderedShifts, _| p.order.len(),
        |p, _, i| p.order.get(i).copied(),
        |p, _, i, v| p.order[i] = v,
        "order",
        1,
    );
    let mut pool = None;
    for (step, available) in [3, 2, 3].into_iter().enumerate() {
        if step != 0 {
            scope.apply_committed_move(&swap);
        }
        let plan = scope.working_solution();
        assert_eq!(plan.workers, [Some(0), Some(1)]);
        assert_eq!(plan.positions, [step % 2, 1 - step % 2]);
        let context =
            MoveStreamContext::default().at_generation(scope.working_solution_generation());
        let drain = |pool: &mut AssignmentPool| {
            let mut cursor = selector.open_group(&groups, pool, scope.score_director(), context);
            let mut work = Ledger::new(vec![vec![selector.family_count()]], 1);
            work.protect_effects = true;
            work.start_step();
            let mut stream = Vec::new();
            while let Some(id) =
                cursor.pull_group(plan, &mut || false, &mut work, |_, _, _| 0, |_, _| 0)
            {
                let mov = cursor.take_candidate(id);
                stream.push(
                    mov.edits()
                        .iter()
                        .map(|edit| (edit.entity_index, edit.to_value))
                        .collect::<Vec<_>>(),
                );
            }
            *pool = cursor.into_pooled_assignment();
            (stream, work.meter.index_rows)
        };
        let warm = drain(&mut pool);
        assert_eq!(warm, drain(&mut None));
        assert_eq!(warm.0, [vec![(1, Some(available))]]);
        assert_eq!(warm.1, 2);
        assert_eq!(drain(&mut pool), (warm.0, 0));
    }
}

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
