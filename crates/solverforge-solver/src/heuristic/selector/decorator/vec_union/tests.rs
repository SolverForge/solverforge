use solverforge_core::domain::PlanningSolution;
use solverforge_core::domain::SolutionDescriptor;
use solverforge_core::score::SoftScore;
use solverforge_scoring::Director;
use std::any::TypeId;
use std::borrow::Cow;
use std::cell::Cell;

use super::*;
#[path = "tests/arithmetic.rs"]
mod arithmetic;
#[path = "tests/discovery.rs"]
mod discovery;
#[path = "tests/productivity.rs"]
mod productivity;
use crate::heuristic::r#move::{Move, MoveTabuSignature};
use crate::heuristic::selector::move_selector::{CandidateStore, ResourceMoveCursor};
use std::rc::Rc;

#[derive(Clone, Debug)]
struct TestSolution {
    score: Option<SoftScore>,
}

impl PlanningSolution for TestSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[derive(Clone, Debug)]
struct TestDirector {
    working_solution: TestSolution,
    descriptor: SolutionDescriptor,
}

impl TestDirector {
    fn new() -> Self {
        Self {
            working_solution: TestSolution {
                score: Some(SoftScore::ZERO),
            },
            descriptor: SolutionDescriptor::new("TestSolution", TypeId::of::<TestSolution>()),
        }
    }
}

impl Director<TestSolution> for TestDirector {
    fn working_solution(&self) -> &TestSolution {
        &self.working_solution
    }

    fn working_solution_mut(&mut self) -> &mut TestSolution {
        &mut self.working_solution
    }

    fn calculate_score(&mut self) -> SoftScore {
        SoftScore::ZERO
    }

    fn solution_descriptor(&self) -> &SolutionDescriptor {
        &self.descriptor
    }

    fn clone_working_solution(&self) -> TestSolution {
        self.working_solution.clone()
    }

    fn before_variable_changed(&mut self, _descriptor_index: usize, _entity_index: usize) {}

    fn after_variable_changed(&mut self, _descriptor_index: usize, _entity_index: usize) {}

    fn entity_count(&self, _descriptor_index: usize) -> Option<usize> {
        Some(0)
    }

    fn total_entity_count(&self) -> Option<usize> {
        Some(0)
    }

    fn constraint_metadata(&self) -> Vec<solverforge_scoring::ConstraintMetadata<'_>> {
        Vec::new()
    }
}

fn blank_solution() -> TestSolution {
    TestSolution { score: None }
}

#[derive(Debug, PartialEq, Eq)]
struct TestMove(i32);

impl Move<TestSolution> for TestMove {
    type Undo = ();

    fn is_doable<D: Director<TestSolution>>(&self, _score_director: &D) -> bool {
        true
    }

    fn do_move<D: Director<TestSolution>>(&self, _score_director: &mut D) -> Self::Undo {}

    fn undo_move<D: Director<TestSolution>>(&self, _score_director: &mut D, _undo: Self::Undo) {}

    fn descriptor_index(&self) -> usize {
        0
    }

    fn entity_indices(&self) -> &[usize] {
        &[]
    }

    fn variable_name(&self) -> &str {
        "test"
    }

    fn tabu_signature<D: Director<TestSolution>>(
        &self,
        _score_director: &D,
    ) -> Cow<'_, MoveTabuSignature> {
        panic!("vec union tests do not evaluate tabu signatures")
    }
}

struct TestCursor {
    store: CandidateStore<TestSolution, TestMove>,
    next_index: usize,
    count: usize,
}

impl TestCursor {
    fn new(values: impl IntoIterator<Item = i32>) -> Self {
        let mut store = CandidateStore::new();
        let mut count = 0;
        for value in values {
            store.push(TestMove(value));
            count += 1;
        }
        Self {
            store,
            next_index: 0,
            count,
        }
    }
}

impl MoveCursor<TestSolution, TestMove> for TestCursor {
    fn next_candidate(&mut self, _solution: &TestSolution) -> Option<CandidateId> {
        if self.next_index >= self.count {
            return None;
        }
        let id = CandidateId::new(self.next_index);
        self.next_index += 1;
        Some(id)
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, TestSolution, TestMove>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> TestMove {
        self.store.take_candidate(id)
    }
}

fn drain_values(
    mut cursor: VecUnionMoveCursor<TestSolution, TestMove, TestCursor>,
    solution: &TestSolution,
) -> Vec<i32> {
    let mut values = Vec::new();
    while let Some(id) = cursor.next_candidate(solution) {
        values.push(cursor.take_candidate(id).0);
    }
    values
}

#[test]
fn sequential_drains_each_child_before_next_child() {
    let cursor = VecUnionMoveCursor::new(
        vec![TestCursor::new([1, 2, 3]), TestCursor::new([10, 11])],
        UnionSelectionOrder::Sequential,
        MoveStreamContext::default(),
        vec![1; 2],
    );

    assert_eq!(
        drain_values(cursor, &blank_solution()),
        vec![1, 2, 3, 10, 11]
    );
}

#[test]
fn round_robin_interleaves_uneven_child_lengths_and_skips_empty_children() {
    let cursor = VecUnionMoveCursor::new(
        vec![
            TestCursor::new([1, 2, 3]),
            TestCursor::new([]),
            TestCursor::new([10]),
            TestCursor::new([20, 21]),
        ],
        UnionSelectionOrder::RoundRobin,
        MoveStreamContext::default(),
        vec![1; 4],
    );

    assert_eq!(
        drain_values(cursor, &blank_solution()),
        vec![1, 10, 20, 2, 21, 3]
    );
}

#[test]
fn round_robin_candidates_remain_borrowable_and_takeable_after_interleaving() {
    let mut cursor = VecUnionMoveCursor::new(
        vec![TestCursor::new([1, 2]), TestCursor::new([10, 11])],
        UnionSelectionOrder::RoundRobin,
        MoveStreamContext::default(),
        vec![1; 2],
    );

    let first = cursor.next_candidate(&blank_solution()).unwrap();
    let second = cursor.next_candidate(&blank_solution()).unwrap();
    let third = cursor.next_candidate(&blank_solution()).unwrap();

    assert_eq!(cursor.selector_index(first), Some(0));
    assert_eq!(cursor.selector_index(second), Some(1));
    assert_eq!(cursor.selector_index(third), Some(0));
    assert!(cursor.candidate(second).is_some());
    assert_eq!(cursor.take_candidate(second), TestMove(10));
    assert_eq!(cursor.take_candidate(first), TestMove(1));
    assert_eq!(cursor.take_candidate(third), TestMove(2));
}

#[test]
fn rotating_round_robin_uses_stream_context_offset_without_changing_child_order() {
    let context = MoveStreamContext::new(0, 2, Some(4));
    let cursor = VecUnionMoveCursor::new(
        vec![
            TestCursor::new([1, 2]),
            TestCursor::new([10, 11]),
            TestCursor::new([20, 21]),
        ],
        UnionSelectionOrder::RotatingRoundRobin,
        context,
        vec![1; 3],
    );

    let offset = context.start_offset(3, 0xA11C_E5E1_EC70_0001);
    let expected = match offset {
        0 => vec![1, 10, 20, 2, 11, 21],
        1 => vec![10, 20, 1, 11, 21, 2],
        2 => vec![20, 1, 10, 21, 2, 11],
        _ => unreachable!(),
    };
    assert_eq!(drain_values(cursor, &blank_solution()), expected);
}

#[test]
fn stratified_random_keeps_each_child_live_without_materializing_child_moves() {
    let cursor = VecUnionMoveCursor::new(
        vec![
            TestCursor::new([1, 2]),
            TestCursor::new([10, 11]),
            TestCursor::new([20, 21]),
        ],
        UnionSelectionOrder::StratifiedRandom,
        MoveStreamContext::new(3, 42, Some(4)),
        vec![1; 3],
    );

    let values = drain_values(cursor, &blank_solution());
    assert_eq!(values.len(), 6);
    assert!(values.contains(&1));
    assert!(values.contains(&10));
    assert!(values.contains(&20));
}

struct ResourceTestCursor {
    inner: TestCursor,
    pulls: Rc<Cell<usize>>,
    reason: &'static str,
}

impl ResourceTestCursor {
    fn new(
        values: impl IntoIterator<Item = i32>,
        pulls: Rc<Cell<usize>>,
        reason: &'static str,
    ) -> Self {
        Self {
            inner: TestCursor::new(values),
            pulls,
            reason,
        }
    }
}

impl ResourceMoveCursor<TestSolution, TestMove, Vec<&'static str>> for ResourceTestCursor {
    type View<'v>
        = MoveCandidateRef<'v, TestSolution, TestMove>
    where
        Self: 'v,
        TestMove: 'v;

    fn next_candidate_with_resources<D: Director<TestSolution>>(
        &mut self,
        director: &mut D,
        reasons: &mut Vec<&'static str>,
    ) -> Option<CandidateId> {
        self.pulls.set(self.pulls.get() + 1);
        let candidate = self.inner.next_candidate(director.working_solution())?;
        if !reasons.contains(&self.reason) {
            reasons.push(self.reason);
        }
        Some(candidate)
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, TestSolution, TestMove>> {
        self.inner.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> TestMove {
        self.inner.take_candidate(id)
    }

    fn apply_owned_candidate<D: Director<TestSolution>>(
        &mut self,
        id: CandidateId,
        score_director: &mut D,
    ) {
        self.inner.apply_owned_candidate(id, score_director);
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.inner.release_candidate(id)
    }

    fn selector_index(&self, _id: CandidateId) -> Option<usize> {
        None
    }
}

#[test]
fn resource_union_lends_one_reason_store_only_to_reached_children() {
    let first_pulls = Rc::new(Cell::new(0));
    let second_pulls = Rc::new(Cell::new(0));
    let mut cursor = ResourceVecUnionMoveCursor::new(
        vec![
            ResourceTestCursor::new([1, 2], Rc::clone(&first_pulls), "first"),
            ResourceTestCursor::new([10], Rc::clone(&second_pulls), "second"),
        ],
        UnionSelectionOrder::Sequential,
        MoveStreamContext::default(),
        vec![1; 2],
    );
    let mut reasons = Vec::new();

    let first = cursor
        .next_candidate_with_resources(&mut TestDirector::new(), &mut reasons)
        .expect("first candidate");
    assert_eq!(cursor.take_candidate(first), TestMove(1));

    // This models a limited(1) outer composition: dropping before the first
    // child exhausts must not pull the unreached second provider branch.
    drop(cursor);
    assert_eq!(first_pulls.get(), 1);
    assert_eq!(second_pulls.get(), 0);
    assert_eq!(reasons, vec!["first"]);
}

#[test]
fn resource_union_preserves_round_robin_order_and_shared_reason_interning() {
    let first_pulls = Rc::new(Cell::new(0));
    let second_pulls = Rc::new(Cell::new(0));
    let mut cursor = ResourceVecUnionMoveCursor::new(
        vec![
            ResourceTestCursor::new([1, 2], Rc::clone(&first_pulls), "shared"),
            ResourceTestCursor::new([10, 11], Rc::clone(&second_pulls), "shared"),
        ],
        UnionSelectionOrder::RoundRobin,
        MoveStreamContext::default(),
        vec![1; 2],
    );
    let mut reasons = Vec::new();
    let mut values = Vec::new();
    while let Some(id) =
        cursor.next_candidate_with_resources(&mut TestDirector::new(), &mut reasons)
    {
        values.push(cursor.take_candidate(id).0);
    }

    assert_eq!(values, vec![1, 10, 2, 11]);
    assert_eq!(reasons, vec!["shared"]);
    assert!(first_pulls.get() >= 2);
    assert!(second_pulls.get() >= 2);
}
#[test]
fn deferred_pulls_do_not_redraw_or_retire_a_live_branch() {
    use crate::stats::choice::{Ledger, Trial};
    for order in [
        UnionSelectionOrder::RoundRobin,
        UnionSelectionOrder::RotatingRoundRobin,
        UnionSelectionOrder::Sequential,
        UnionSelectionOrder::Random,
        UnionSelectionOrder::StratifiedRandom,
    ] {
        let build =
            || UnionScheduler::new(3, order, MoveStreamContext::new(1, 21, None), vec![1; 3]);
        let mut serial = build();
        let mut batched = build();
        let mut ledger = Ledger::new(vec![vec![0; 3]], 2);
        ledger.protect_effects = true;
        let mut remaining = [2, 0, 4];
        let mut observed = remaining;
        let take = |count: &mut usize| {
            *count = count.checked_sub(1)?;
            Some(CandidateId::new(*count))
        };
        loop {
            let expected = serial.next_child(3, |i| take(&mut remaining[i]));
            ledger.slot(1);
            let deferred = batched.next_observed(3, 0, &mut ledger, |_, w| {
                assert!(w.defer_effect());
                None
            });
            assert!(deferred.is_none());
            ledger.close_window(false);
            let actual = batched.next_observed(3, 0, &mut ledger, |i, _| take(&mut observed[i]));
            assert_eq!(actual, expected);
            ledger.consume(0, Trial::Unscored);
            if expected.is_none() {
                break;
            }
        }
        assert_eq!(observed, [0; 3]);
        assert_eq!(
            ledger.report.nodes[0].iter().map(|c| c.failed).sum::<u64>(),
            3
        );
    }
}

#[test]
fn singleton_orders_preserve_zero_weight_and_deferred_exhaustion_without_scratch() {
    use crate::stats::choice::{Ledger, Trial};
    for order in [
        UnionSelectionOrder::Sequential,
        UnionSelectionOrder::RoundRobin,
        UnionSelectionOrder::RotatingRoundRobin,
        UnionSelectionOrder::Random,
        UnionSelectionOrder::StratifiedRandom,
    ] {
        let build =
            |weight| UnionScheduler::new(1, order, MoveStreamContext::default(), vec![weight]);
        let weighted = matches!(
            order,
            UnionSelectionOrder::Random | UnionSelectionOrder::StratifiedRandom
        );
        if weighted {
            assert!(build(0)
                .next_child(1, |_| panic!("disabled branch"))
                .is_none());
        }
        let mut scheduler = build(if weighted { 7 } else { 1 });
        let mut ledger = Ledger::new(vec![vec![0]], 2);
        ledger.protect_effects = true;
        ledger.slot(1);
        assert!(scheduler
            .next_observed(1, 0, &mut ledger, |_, w| {
                assert!(w.defer_effect());
                None
            })
            .is_none());
        ledger.close_window(false);
        let id = CandidateId::new(4);
        assert_eq!(
            scheduler.next_observed(1, 0, &mut ledger, |_, _| Some(id)),
            Some((0, id))
        );
        ledger.consume(0, Trial::Unscored);
        assert!(scheduler
            .next_observed(1, 0, &mut ledger, |_, _| None)
            .is_none());
        assert!(scheduler
            .next_child(1, |_| panic!("retired branch"))
            .is_none());
        ledger.close_window(true);
        assert_eq!(ledger.report.nodes[0][0].failed, 1);
        assert_eq!(scheduler.scratch_capacity(), 0);
    }
}
