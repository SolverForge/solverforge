// Tests for ChangeMove operations.

use super::*;

#[derive(Clone, Debug, PartialEq)]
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

fn get_priority(s: &TaskSolution, i: usize, _variable_index: usize) -> Option<i32> {
    s.tasks.get(i).and_then(|t| t.priority)
}

fn set_priority(s: &mut TaskSolution, i: usize, _variable_index: usize, v: Option<i32>) {
    if let Some(task) = s.tasks.get_mut(i) {
        task.priority = v;
    }
}

fn create_director(tasks: Vec<Task>) -> ScoreDirector<TaskSolution, ()> {
    let solution = TaskSolution { tasks, score: None };
    let descriptor = SolutionDescriptor::new("TaskSolution", TypeId::of::<TaskSolution>());
    ScoreDirector::simple(solution, descriptor, |s, _| s.tasks.len())
}

#[test]
fn test_change_move_is_doable() {
    let tasks = vec![
        Task {
            id: 0,
            priority: Some(1),
        },
        Task {
            id: 1,
            priority: Some(2),
        },
    ];
    let director = create_director(tasks);

    // Different value - doable
    let m = ChangeMove::<_, i32>::new(0, Some(5), get_priority, set_priority, 0, "priority", 0);
    assert!(m.is_doable(&director));

    // Same value - not doable
    let m = ChangeMove::<_, i32>::new(0, Some(1), get_priority, set_priority, 0, "priority", 0);
    assert!(!m.is_doable(&director));
}

#[test]
fn test_change_move_do_move() {
    let tasks = vec![Task {
        id: 0,
        priority: Some(1),
    }];
    let mut director = create_director(tasks);

    let m = ChangeMove::<_, i32>::new(0, Some(5), get_priority, set_priority, 0, "priority", 0);
    m.do_move(&mut director);

    let val = get_priority(director.working_solution(), 0, 0);
    assert_eq!(val, Some(5));
}

#[test]
fn test_change_move_to_none() {
    let tasks = vec![Task {
        id: 0,
        priority: Some(5),
    }];
    let mut director = create_director(tasks);

    let m = ChangeMove::<_, i32>::new(0, None, get_priority, set_priority, 0, "priority", 0);
    assert!(m.is_doable(&director));

    m.do_move(&mut director);

    let val = get_priority(director.working_solution(), 0, 0);
    assert_eq!(val, None);
}

#[test]
fn test_change_move_entity_indices() {
    let m = ChangeMove::<TaskSolution, i32>::new(
        3,
        Some(5),
        get_priority,
        set_priority,
        0,
        "priority",
        0,
    );
    assert_eq!(m.entity_indices(), &[3]);
}

/// A value that counts how many clones separate it from the original.
#[derive(Debug)]
struct Payload {
    label: &'static str,
    copies: usize,
}

impl Clone for Payload {
    fn clone(&self) -> Self {
        Self {
            label: self.label,
            copies: self.copies + 1,
        }
    }
}

impl PartialEq for Payload {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
    }
}

#[derive(Clone, Debug)]
struct PayloadSolution {
    value: Option<Payload>,
    score: Option<SoftScore>,
}

impl PlanningSolution for PayloadSolution {
    type Score = SoftScore;
    fn score(&self) -> Option<Self::Score> {
        self.score
    }
    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[test]
fn repeated_trials_keep_the_value_and_copy_it_only_into_the_solution() {
    let descriptor = SolutionDescriptor::new("PayloadSolution", TypeId::of::<PayloadSolution>());
    let solution = PayloadSolution {
        value: Some(Payload {
            label: "old",
            copies: 0,
        }),
        score: None,
    };
    let mut director = ScoreDirector::simple(solution, descriptor, |_, _| 1);
    let mov = ChangeMove::new(
        0,
        Some(Payload {
            label: "new",
            copies: 0,
        }),
        |s: &PayloadSolution, _, _| s.value.clone(),
        |s: &mut PayloadSolution, _, _, value| s.value = value,
        0,
        "value",
        0,
    );

    for trial in 1..=3 {
        assert!(mov.is_doable(&director));
        let undo = mov.do_move(&mut director);
        let placed = director.working_solution().value.as_ref().unwrap();
        assert_eq!((placed.label, placed.copies), ("new", 1));
        let retained = mov.to_value().unwrap();
        assert_eq!((retained.label, retained.copies), ("new", 0));

        // Each trial captures the old value once; undo moves it back.
        mov.undo_move(&mut director, undo);
        let restored = director.working_solution().value.as_ref().unwrap();
        assert_eq!((restored.label, restored.copies), ("old", trial));
    }
}
