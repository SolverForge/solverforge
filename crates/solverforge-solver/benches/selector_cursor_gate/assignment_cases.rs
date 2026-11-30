/* Grouped-scalar assignment cases over a rostering-shaped assignment group:
every shift is a required row, a nurse holds one shift per day (capacity
key), the day is the sequence key, and a late shift may not precede an early
shift of the same nurse on the next day (assignment rule).

`assignment_required` solves the group with the default runtime, whose
required cursor places every row one move at a time: the work a generated
rostering model pays before local search. The configuration sets no termination, so the default
runtime ends the solve after construction. The cross-tree order hash is the
constructed roster.

`assignment_neighborhood` enumerates the compiled grouped-scalar
local-search neighborhood of the same group over a fixed feasible roster:
every assignment family a grouped local-search step opens, including the
augmenting-path repairs. The roster is built directly, so the case measures
only the neighborhood. */

const ASSIGNMENT_DAYS: usize = 28;
const ASSIGNMENT_SHIFTS_PER_DAY: usize = 18;
const ASSIGNMENT_NURSES: usize = 24;
const ASSIGNMENT_ROWS: usize = ASSIGNMENT_DAYS * ASSIGNMENT_SHIFTS_PER_DAY;
const ASSIGNMENT_NEIGHBORHOOD_CANDIDATES: usize = 2_016;

fn assignment_day(entity: usize) -> usize {
    entity / ASSIGNMENT_SHIFTS_PER_DAY
}

fn assignment_shift_type(entity: usize) -> usize {
    entity % ASSIGNMENT_SHIFTS_PER_DAY % 3
}

fn assignment_row_required(_: &Plan, _: usize) -> bool {
    true
}

fn assignment_capacity_key(_: &Plan, entity: usize, nurse: usize) -> Option<usize> {
    Some(nurse * ASSIGNMENT_DAYS + assignment_day(entity))
}

fn assignment_sequence_key(_: &Plan, entity: usize, _: usize) -> Option<usize> {
    Some(assignment_day(entity))
}

fn assignment_rule(
    _: &Plan,
    left: usize,
    left_nurse: usize,
    right: usize,
    right_nurse: usize,
) -> bool {
    left_nurse != right_nurse
        || assignment_day(left) + 1 != assignment_day(right)
        || !(assignment_shift_type(left) == 2 && assignment_shift_type(right) == 0)
}

fn assignment_nurse(entity: &dyn std::any::Any) -> Option<usize> {
    entity
        .downcast_ref::<Vehicle>()
        .expect("an assignment row is a Vehicle")
        .visits
        .first()
        .copied()
}

fn assign_nurse(entity: &mut dyn std::any::Any, nurse: Option<usize>) {
    let visits = &mut entity
        .downcast_mut::<Vehicle>()
        .expect("an assignment row is a Vehicle")
        .visits;
    visits.clear();
    visits.extend(nurse);
}

fn assignment_variables() -> [VariableDescriptor; 1] {
    [VariableDescriptor::genuine("first")
        .with_allows_unassigned(true)
        .with_usize_accessors(assignment_nurse, assign_nurse)]
}

fn assignment_slot() -> ScalarVariableSlot<Plan> {
    ScalarVariableSlot::new(
        0,
        0,
        "Vehicle",
        entity_count,
        "first",
        first_get,
        first_set,
        ValueSource::CountableRange {
            from: 0,
            to: ASSIGNMENT_NURSES,
        },
        true,
    )
}

fn assignment_context() -> Context {
    let slot = assignment_slot();
    let group = ScalarGroupBinding::bind(
        ScalarGroup::assignment(
            "shift_assignment",
            ScalarTarget::from_descriptor_index(0, "first"),
        )
        .with_required_entity(assignment_row_required)
        .with_capacity_key(assignment_capacity_key)
        .with_sequence_key(assignment_sequence_key)
        .with_assignment_rule(assignment_rule),
        &[slot],
    );
    SearchContext::new(
        descriptor(&assignment_variables()),
        RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(vec![group]),
        Some(SEED),
    )
    .expect("the assignment gate model must bind to its descriptor")
}

fn assignment_config() -> SolverConfig {
    SolverConfig {
        random_seed: Some(SEED),
        ..SolverConfig::default()
    }
}

fn assignment_runner() -> Runner {
    Runner::compile(&assignment_config(), assignment_context())
        .expect("the assignment gate configuration must compile")
}

fn assignment_required() {
    let mut runners = (0..iterations())
        .map(|_| assignment_runner())
        .collect::<Vec<_>>();
    let variables = assignment_variables();
    emit("assignment_required", ASSIGNMENT_ROWS, || {
        let mut count = 0;
        let mut roster = FNV_OFFSET;
        for runner in &mut runners {
            let mut scope =
                SolverScope::new(plan_director(unassigned_plan(ASSIGNMENT_ROWS), &variables));
            scope.start_solving();
            runner.solve(&mut scope);
            for shift in &scope.working_solution().vehicles {
                let nurse = *shift
                    .visits
                    .first()
                    .expect("required construction assigns every shift");
                mix(&mut roster, nurse);
                count += 1;
            }
        }
        (count, roster, roster)
    });
}

/* A feasible roster: shift `s` of day `d` goes to nurse `(s + 6d) mod 24`,
so a nurse works at most one shift a day and keeps its shift type from one
day to the next, which never puts a late shift before an early one. */
fn assignment_roster() -> Plan {
    Plan {
        vehicles: (0..ASSIGNMENT_ROWS)
            .map(|entity| Vehicle {
                visits: vec![
                    (entity % ASSIGNMENT_SHIFTS_PER_DAY + 6 * assignment_day(entity))
                        % ASSIGNMENT_NURSES,
                ],
            })
            .collect(),
        score: None,
    }
}

fn assignment_neighborhood() {
    neighborhood_case(
        "assignment_neighborhood",
        ASSIGNMENT_NEIGHBORHOOD_CANDIDATES,
        plan_director(assignment_roster(), &assignment_variables()),
        compile_neighborhood(
            assignment_context(),
            MoveSelectorConfig::GroupedScalarMoveSelector(GroupedScalarMoveSelectorConfig {
                selection_order: CANONICAL,
                selection_metric: None,
                group_name: "shift_assignment".to_string(),
                value_candidate_limit: None,
                max_moves_per_step: None,
                require_hard_improvement: false,
            }),
        ),
    );
}
