// Tests for zero-erasure move selectors.

use solverforge_core::domain::{
    EntityCollectionExtractor, EntityDescriptor, PlanningSolution, SolutionDescriptor,
};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;
use std::borrow::Cow;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{
    CandidateStore, ChangeMoveSelector, MoveCursor, MoveSelector,
};

#[derive(Clone, Debug)]
struct Task {
    id: usize,
    priority: Option<i32>,
}

#[derive(Clone, Debug)]
struct TaskSolution {
    tasks: Vec<Task>,
    score: Option<SoftScore>,
}

impl PlanningSolution for TaskSolution {
    type Score = SoftScore;
    fn score(&self) -> Option<Self::Score> {
        self.score
    }
    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn get_tasks(s: &TaskSolution) -> &Vec<Task> {
    &s.tasks
}

fn get_tasks_mut(s: &mut TaskSolution) -> &mut Vec<Task> {
    &mut s.tasks
}

// Concrete getter - zero erasure
fn get_priority(s: &TaskSolution, idx: usize, _variable_index: usize) -> Option<i32> {
    s.tasks.get(idx).and_then(|t| t.priority)
}

// Concrete setter - zero erasure
fn set_priority(s: &mut TaskSolution, idx: usize, _variable_index: usize, v: Option<i32>) {
    if let Some(task) = s.tasks.get_mut(idx) {
        task.priority = v;
    }
}

fn create_director(tasks: Vec<Task>) -> ScoreDirector<TaskSolution, ()> {
    let solution = TaskSolution { tasks, score: None };

    let extractor = Box::new(EntityCollectionExtractor::new(
        "Task",
        "tasks",
        get_tasks,
        get_tasks_mut,
    ));
    let entity_desc =
        EntityDescriptor::new("Task", TypeId::of::<Task>(), "tasks").with_extractor(extractor);

    let descriptor = SolutionDescriptor::new("TaskSolution", TypeId::of::<TaskSolution>())
        .with_entity(entity_desc);

    ScoreDirector::simple(solution, descriptor, |s, _| s.tasks.len())
}

#[derive(Debug)]
struct StoredMove(Arc<AtomicUsize>);

impl Drop for StoredMove {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Move<TaskSolution> for StoredMove {
    type Undo = ();

    fn is_doable<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &D,
    ) -> bool {
        true
    }

    fn do_move<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &mut D,
    ) -> Self::Undo {
    }

    fn undo_move<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &mut D,
        _undo: Self::Undo,
    ) {
    }

    fn descriptor_index(&self) -> usize {
        0
    }

    fn entity_indices(&self) -> &[usize] {
        &[]
    }

    fn variable_name(&self) -> &str {
        "stored"
    }

    fn tabu_signature<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &D,
    ) -> Cow<'_, crate::heuristic::r#move::MoveTabuSignature> {
        let scope = crate::heuristic::r#move::metadata::MoveTabuScope::new(0, "stored");
        Cow::Owned(crate::heuristic::r#move::MoveTabuSignature::new(
            scope,
            &[1],
            &[1],
        ))
    }
}

#[test]
fn candidate_store_releases_payloads_without_reusing_stable_ids() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let first = store.push(StoredMove(Arc::clone(&drops)));
    let second = store.push(StoredMove(Arc::clone(&drops)));

    assert!(store.release_candidate(first));
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(store.candidate(first).is_none());
    assert!(!store.release_candidate(first));

    let third = store.push(StoredMove(Arc::clone(&drops)));
    assert_eq!(third.index(), 2);
    assert!(store.candidate(first).is_none());

    drop(store.take_candidate(third));
    assert!(store.release_candidate(second));
    assert_eq!(drops.load(Ordering::SeqCst), 3);
}

#[test]
fn streamed_ids_need_no_table_and_never_alias_later_overlaps() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let next = || StoredMove(Arc::clone(&drops));
    for i in 0..4096 {
        let id = store.push(next());
        assert_eq!(id.index(), i);
        assert!(store.release_candidate(id));
        assert!(store.candidate(id).is_none());
    }
    assert_eq!(store.take_position_pool().capacity(), 0);
    for _ in 0..3 {
        let first = store.push(next());
        let second = store.push(next());
        let third = store.push(next());
        assert!(store.release_candidate(first));
        assert!(store.get_mut(third).is_some());
        drop(store.take_candidate(second));
        assert!(store.release_candidate(third));
        let fresh = store.push(next());
        assert_eq!(fresh.index(), third.index() + 1);
        assert!(!store.release_candidate(first));
        assert!(store.candidate(third).is_none());
        assert!(store.release_candidate(fresh));
    }
    assert_eq!(drops.load(Ordering::SeqCst), store.len());
}

#[test]
fn candidate_store_tracks_displaced_ids_across_repeated_holes() {
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let mut issued = Vec::new();
    for i in 0..128 {
        let payload = StoredMove(Arc::new(AtomicUsize::new(i)));
        let id = store.push(payload);
        assert_eq!(id.index(), i);
        issued.push((id, true));
        if i % 3 != 0 {
            let (removed, live) = &mut issued[i / 2];
            if i % 2 == 0 && *live {
                let taken = store.take_candidate(*removed);
                assert_eq!(taken.0.load(Ordering::Relaxed), removed.index());
            } else {
                assert_eq!(store.release_candidate(*removed), *live);
            }
            *live = false;
        }
        for &(key, live) in &issued {
            assert_eq!(store.candidate(key).is_some(), live);
            assert_eq!(
                store.get_mut(key).map(|m| m.0.load(Ordering::Relaxed)),
                live.then_some(key.index())
            );
        }
    }
}

#[derive(Clone, Debug)]
struct CountedTask {
    value: Option<CountedValue>,
}

#[derive(Clone, Debug)]
struct CountedSolution {
    tasks: Vec<CountedTask>,
    score: Option<SoftScore>,
}

impl PlanningSolution for CountedSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[derive(Debug)]
struct CountedValue {
    id: usize,
    cloned: Arc<AtomicUsize>,
}

impl Clone for CountedValue {
    fn clone(&self) -> Self {
        self.cloned.fetch_add(1, Ordering::SeqCst);
        Self {
            id: self.id,
            cloned: Arc::clone(&self.cloned),
        }
    }
}

impl PartialEq for CountedValue {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

fn get_counted_tasks(s: &CountedSolution) -> &Vec<CountedTask> {
    &s.tasks
}

fn get_counted_tasks_mut(s: &mut CountedSolution) -> &mut Vec<CountedTask> {
    &mut s.tasks
}

fn get_counted_value(
    s: &CountedSolution,
    idx: usize,
    _variable_index: usize,
) -> Option<CountedValue> {
    s.tasks.get(idx).and_then(|task| task.value.clone())
}

fn set_counted_value(
    s: &mut CountedSolution,
    idx: usize,
    _variable_index: usize,
    v: Option<CountedValue>,
) {
    if let Some(task) = s.tasks.get_mut(idx) {
        task.value = v;
    }
}

fn create_counted_director(tasks: Vec<CountedTask>) -> ScoreDirector<CountedSolution, ()> {
    let solution = CountedSolution { tasks, score: None };

    let extractor = Box::new(EntityCollectionExtractor::new(
        "CountedTask",
        "tasks",
        get_counted_tasks,
        get_counted_tasks_mut,
    ));
    let entity_desc = EntityDescriptor::new("CountedTask", TypeId::of::<CountedTask>(), "tasks")
        .with_extractor(extractor);

    let descriptor = SolutionDescriptor::new("CountedSolution", TypeId::of::<CountedSolution>())
        .with_entity(entity_desc);

    ScoreDirector::simple(solution, descriptor, |s, _| s.tasks.len())
}

#[test]
fn test_change_move_selector() {
    let director = create_director(vec![
        Task {
            id: 0,
            priority: Some(1),
        },
        Task {
            id: 1,
            priority: Some(2),
        },
        Task {
            id: 2,
            priority: Some(3),
        },
    ]);

    // Verify entity IDs
    let solution = director.working_solution();
    assert_eq!(solution.tasks[0].id, 0);
    assert_eq!(solution.tasks[1].id, 1);
    assert_eq!(solution.tasks[2].id, 2);

    let selector = ChangeMoveSelector::simple(
        get_priority,
        set_priority,
        0,
        0,
        "priority",
        vec![10, 20, 30],
    );

    let moves: Vec<_> = selector.iter_moves(&director).collect();

    // 3 entities * 3 values = 9 moves
    assert_eq!(moves.len(), 9);
    assert_eq!(selector.size(&director), 9);

    // Verify first move structure
    let first = &moves[0];
    assert_eq!(first.entity_index(), 0);
    assert_eq!(first.to_value(), Some(&10));
}

#[test]
fn change_selector_emits_single_to_none_move_for_assigned_entities_when_enabled() {
    let director = create_director(vec![
        Task {
            id: 0,
            priority: Some(1),
        },
        Task {
            id: 1,
            priority: None,
        },
    ]);

    let selector =
        ChangeMoveSelector::simple(get_priority, set_priority, 0, 0, "priority", vec![10, 20])
            .with_allows_unassigned(true);

    let moves: Vec<_> = selector.iter_moves(&director).collect();

    assert_eq!(selector.size(&director), 5);
    assert_eq!(moves.len(), 5);
    assert_eq!(
        moves
            .iter()
            .filter(|mov| mov.entity_index() == 0)
            .map(|mov| mov.to_value().copied())
            .collect::<Vec<_>>(),
        vec![Some(10), Some(20), None]
    );
    assert_eq!(
        moves
            .iter()
            .filter(|mov| mov.entity_index() == 1)
            .map(|mov| mov.to_value().copied())
            .collect::<Vec<_>>(),
        vec![Some(10), Some(20)]
    );
}

#[test]
fn change_selector_does_not_emit_to_none_without_unassigned_support() {
    let director = create_director(vec![Task {
        id: 0,
        priority: Some(1),
    }]);

    let selector =
        ChangeMoveSelector::simple(get_priority, set_priority, 0, 0, "priority", vec![10, 20]);

    let moves: Vec<_> = selector.iter_moves(&director).collect();

    assert_eq!(selector.size(&director), 2);
    assert!(moves.iter().all(|mov| mov.to_value().is_some()));
}

#[test]
fn change_selector_materializes_values_on_open_and_moves_on_demand() {
    let director = create_counted_director(vec![CountedTask { value: None }]);
    let cloned = Arc::new(AtomicUsize::new(0));
    let values = (0..10)
        .map(|id| CountedValue {
            id,
            cloned: Arc::clone(&cloned),
        })
        .collect();
    let selector = ChangeMoveSelector::simple(
        get_counted_value,
        set_counted_value,
        0,
        0,
        "counted",
        values,
    );

    let mut cursor = selector.open_cursor(&director);

    assert_eq!(cloned.load(Ordering::SeqCst), 10);

    let first = cursor
        .next_owned_candidate(director.working_solution())
        .expect("first move should be available");
    assert_eq!(first.entity_index(), 0);
    assert_eq!(first.to_value().map(|value| value.id), Some(0));
    // Values materialize once at open; the per-pull handoff moves them out of
    // the cursor's drained slot, so no additional copy is counted here.
    assert_eq!(cloned.load(Ordering::SeqCst), 10);

    let next_two: Vec<_> = (0..2)
        .filter_map(|_| cursor.next_owned_candidate(director.working_solution()))
        .collect();
    assert_eq!(next_two.len(), 2);
    assert_eq!(
        next_two
            .iter()
            .map(|mov| mov.to_value().map(|value| value.id))
            .collect::<Vec<_>>(),
        vec![Some(1), Some(2)]
    );
    assert_eq!(cloned.load(Ordering::SeqCst), 10);
}

#[test]
fn test_change_do_and_undo() {
    let mut director = create_director(vec![Task {
        id: 0,
        priority: Some(1),
    }]);

    let selector =
        ChangeMoveSelector::simple(get_priority, set_priority, 0, 0, "priority", vec![99]);

    let moves: Vec<_> = selector.iter_moves(&director).collect();
    assert_eq!(moves.len(), 1);

    let m = &moves[0];
    assert!(m.is_doable(&director));

    {
        let undo = m.do_move(&mut director);

        // Verify change using concrete getter - zero erasure
        let val = get_priority(director.working_solution(), 0, 0);
        assert_eq!(val, Some(99));

        m.undo_move(&mut director, undo);
    }

    // Verify restored using concrete getter
    let val = get_priority(director.working_solution(), 0, 0);
    assert_eq!(val, Some(1));
}
