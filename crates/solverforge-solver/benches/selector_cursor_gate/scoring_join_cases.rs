/* Join scoring case: incremental score-director churn through the join
operators a fluent model builds for pairs of rows that share a key.

- a same-collection self-join (`for_each(..).join(equal(..))`) whose authored
  filter rejects nearly every pair, the `SelfJoinNode` path;
- a cross join of a filtered collection with its own unfiltered source
  (`for_each(..).filter(..).join((source, equal_bi(..)))`), where one
  notification inserts the changed row on both join sides at once;
- a cross join against a second collection whose filter rejects most pairs.

Every change moves one shift to another employee or to none, so both join
sides retract and re-insert on each notification. Run with
`BENCH_CASES="scoring_joins"`.
*/

const JOIN_SHIFTS: usize = 2_048;
const JOIN_EMPLOYEES: usize = 128;
const JOIN_CHANGES: usize = 2_048;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct JoinShift {
    index: usize,
    employee: Option<usize>,
    start: i64,
    end: i64,
}

#[derive(Clone, Debug)]
struct JoinEmployee {
    id: usize,
    unavailable_day: i64,
}

#[derive(Clone, Debug)]
struct JoinPlan {
    shifts: Vec<JoinShift>,
    employees: Vec<JoinEmployee>,
    score: Option<HardSoftScore>,
}

impl PlanningSolution for JoinPlan {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn join_shifts(plan: &JoinPlan) -> &[JoinShift] {
    plan.shifts.as_slice()
}

fn join_employees(plan: &JoinPlan) -> &[JoinEmployee] {
    plan.employees.as_slice()
}

fn join_overlap(left: &JoinShift, right: &JoinShift) -> i64 {
    (left.end.min(right.end) - left.start.max(right.start)).max(0)
}

fn join_constraints() -> impl ConstraintSet<JoinPlan, HardSoftScore> {
    let shifts = || {
        solverforge_scoring::stream::collection_extract::source(
            join_shifts as fn(&JoinPlan) -> &[JoinShift],
            solverforge_scoring::stream::collection_extract::ChangeSource::Descriptor(0),
        )
    };
    let factory = ConstraintFactory::<JoinPlan, HardSoftScore>::new;
    (
        factory()
            .for_each(shifts())
            .join(solverforge_scoring::stream::joiner::equal(
                |shift: &JoinShift| shift.employee,
            ))
            .filter(|left: &JoinShift, right: &JoinShift| {
                left.employee.is_some() && join_overlap(left, right) > 0
            })
            .penalize(|left: &JoinShift, right: &JoinShift| {
                HardSoftScore::of_hard(join_overlap(left, right))
            })
            .named("Overlap"),
        factory()
            .for_each(shifts())
            .filter(|shift: &JoinShift| shift.employee.is_some())
            .join((
                shifts(),
                equal_bi(
                    |left: &JoinShift| left.employee,
                    |right: &JoinShift| right.employee,
                ),
            ))
            .filter(|left: &JoinShift, right: &JoinShift| {
                left.index < right.index && right.start - left.end < 60 && left.end <= right.start
            })
            .penalize(HardSoftScore::of_soft(1))
            .named("Short rest"),
        factory()
            .for_each(shifts())
            .join((
                solverforge_scoring::stream::collection_extract::source(
                    join_employees as fn(&JoinPlan) -> &[JoinEmployee],
                    solverforge_scoring::stream::collection_extract::ChangeSource::Static,
                ),
                equal_bi(
                    |shift: &JoinShift| shift.employee,
                    |employee: &JoinEmployee| Some(employee.id),
                ),
            ))
            .filter(|shift: &JoinShift, employee: &JoinEmployee| {
                shift.start / 1_440 == employee.unavailable_day
            })
            .penalize(HardSoftScore::of_hard(10))
            .named("Unavailable"),
    )
}

fn join_plan() -> JoinPlan {
    JoinPlan {
        shifts: (0..JOIN_SHIFTS)
            .map(|index| {
                let start = ((index * 37) % 28) as i64 * 1_440 + ((index % 3) as i64) * 480;
                JoinShift {
                    index,
                    employee: (index % 29 != 0).then_some(index % JOIN_EMPLOYEES),
                    start,
                    end: start + 480,
                }
            })
            .collect(),
        employees: (0..JOIN_EMPLOYEES)
            .map(|id| JoinEmployee {
                id,
                unavailable_day: (id % 28) as i64,
            })
            .collect(),
        score: None,
    }
}

fn scoring_joins() {
    let mut director = ScoreDirector::new(join_plan(), join_constraints());
    black_box(director.calculate_score());
    emit("scoring_joins", JOIN_CHANGES, || {
        let mut count = 0;
        let mut order = 0xCBF2_9CE4_8422_2325;
        let mut scores = 0xCBF2_9CE4_8422_2325;
        for _ in 0..iterations() {
            for change in 0..JOIN_CHANGES {
                let shift = change.wrapping_mul(193) % JOIN_SHIFTS;
                director.before_variable_changed(0, shift);
                let assigned = &mut director.working_solution_mut().shifts[shift].employee;
                *assigned = match *assigned {
                    None => Some(change % JOIN_EMPLOYEES),
                    Some(employee) if employee + 1 == JOIN_EMPLOYEES => None,
                    Some(employee) => Some(employee + 1),
                };
                director.after_variable_changed(0, shift);
                let score = director.get_score();
                mix(&mut order, shift);
                mix_u64(&mut scores, score.hard() as u64);
                mix_u64(&mut scores, score.soft() as u64);
                count += 1;
            }
        }
        (count, order, scores)
    });
}
