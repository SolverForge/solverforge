use super::*;

mod prefix;

#[derive(Clone, Debug)]
struct CompoundSolution {
    left: Vec<Option<usize>>,
    right: Vec<Option<usize>>,
    /// Right rows holding this value are pinned.
    pinned_right: Option<usize>,
    score: Option<SoftScore>,
}

impl PlanningSolution for CompoundSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }

    const HAS_PINNED_ENTITIES: bool = true;

    fn is_entity_pinned(&self, descriptor_index: usize, entity_index: usize) -> bool {
        descriptor_index == 1
            && self.pinned_right.is_some()
            && self.right.get(entity_index) == Some(&self.pinned_right)
    }
}

fn get_left(
    solution: &CompoundSolution,
    entity_index: usize,
    _variable_index: usize,
) -> Option<usize> {
    solution.left[entity_index]
}

fn set_left(
    solution: &mut CompoundSolution,
    entity_index: usize,
    _variable_index: usize,
    value: Option<usize>,
) {
    solution.left[entity_index] = value;
}

fn get_right(
    solution: &CompoundSolution,
    entity_index: usize,
    _variable_index: usize,
) -> Option<usize> {
    solution.right[entity_index]
}

fn set_right(
    solution: &mut CompoundSolution,
    entity_index: usize,
    _variable_index: usize,
    value: Option<usize>,
) {
    solution.right[entity_index] = value;
}

fn legal_to_three(
    _solution: &CompoundSolution,
    _entity_index: usize,
    _variable_index: usize,
    value: Option<usize>,
) -> bool {
    value == Some(3)
}

fn compound_edit(
    descriptor_index: usize,
    entity_index: usize,
    variable_index: usize,
    variable_name: &'static str,
    to_value: Option<usize>,
    getter: fn(&CompoundSolution, usize, usize) -> Option<usize>,
    setter: fn(&mut CompoundSolution, usize, usize, Option<usize>),
) -> CompoundScalarEdit<'static, CompoundSolution> {
    CompoundScalarEdit::static_edit(
        descriptor_index,
        entity_index,
        variable_index,
        variable_name,
        to_value,
        getter,
        setter,
        None,
    )
}

struct RecordingCompoundDirector {
    working_solution: CompoundSolution,
    descriptor: SolutionDescriptor,
    scores: usize,
    after_snapshots: Vec<(Option<usize>, Option<usize>)>,
}

impl RecordingCompoundDirector {
    fn new(solution: CompoundSolution) -> Self {
        Self {
            working_solution: solution,
            descriptor: SolutionDescriptor::new(
                "CompoundSolution",
                TypeId::of::<CompoundSolution>(),
            ),
            scores: 0,
            after_snapshots: Vec::new(),
        }
    }
}

impl Director<CompoundSolution> for RecordingCompoundDirector {
    fn working_solution(&self) -> &CompoundSolution {
        &self.working_solution
    }

    fn working_solution_mut(&mut self) -> &mut CompoundSolution {
        &mut self.working_solution
    }

    fn calculate_score(&mut self) -> SoftScore {
        self.scores += 1;
        SoftScore::ZERO
    }

    fn solution_descriptor(&self) -> &SolutionDescriptor {
        &self.descriptor
    }

    fn clone_working_solution(&self) -> CompoundSolution {
        self.working_solution.clone()
    }

    fn before_variable_changed(&mut self, _descriptor_index: usize, _entity_index: usize) {}

    fn after_variable_changed(&mut self, _descriptor_index: usize, _entity_index: usize) {
        self.after_snapshots
            .push((self.working_solution.left[0], self.working_solution.left[1]));
    }

    fn entity_count(&self, descriptor_index: usize) -> Option<usize> {
        (descriptor_index == 0).then_some(self.working_solution.left.len())
    }

    fn total_entity_count(&self) -> Option<usize> {
        Some(self.working_solution.left.len())
    }

    fn constraint_metadata(&self) -> Vec<solverforge_scoring::ConstraintMetadata<'_>> {
        Vec::new()
    }
}

#[test]
fn compound_scalar_applies_and_undoes_multiple_edits_atomically() {
    let solution = CompoundSolution {
        left: vec![Some(0); 8],
        right: vec![Some(1); 8],
        pinned_right: None,
        score: None,
    };
    let mut director = ScoreDirector::simple_zero(solution);
    let mov = CompoundScalarMove::new(
        "pair",
        vec![
            compound_edit(0, 0, 0, "left", Some(2), get_left, set_left),
            compound_edit(1, 0, 0, "right", Some(3), get_right, set_right),
        ],
    );

    let mut recording = SnapshotDirector::new(&mut director);
    assert!(mov.is_doable(&director));
    mov.do_move(&mut recording);
    assert_eq!(director.working_solution().left[0], Some(2));
    assert_eq!(director.working_solution().right[0], Some(3));
    recording.undo_changes();

    assert_eq!(director.working_solution().left[0], Some(0));
    assert_eq!(director.working_solution().right[0], Some(1));
}

#[test]
fn compound_scalar_applies_all_edits_before_after_notifications() {
    let solution = CompoundSolution {
        left: vec![Some(0), Some(1)],
        right: vec![],
        pinned_right: None,
        score: None,
    };
    let mut director = RecordingCompoundDirector::new(solution);
    let mov = CompoundScalarMove::new(
        "batch",
        vec![
            compound_edit(0, 0, 0, "left", Some(2), get_left, set_left),
            compound_edit(0, 1, 0, "left", Some(3), get_left, set_left),
        ],
    );

    mov.do_move(&mut director);

    assert_eq!(director.working_solution.left, vec![Some(2), Some(3)]);
    assert_eq!(
        director.after_snapshots,
        vec![(Some(2), Some(3)), (Some(2), Some(3))]
    );
}

#[test]
fn compound_scalar_reports_each_affected_scope_and_tabu_token() {
    let solution = CompoundSolution {
        left: vec![Some(0); 8],
        right: vec![Some(1); 8],
        pinned_right: None,
        score: None,
    };
    let director = ScoreDirector::simple_zero(solution);
    let mov = CompoundScalarMove::new(
        "pair",
        vec![
            compound_edit(0, 4, 0, "left", Some(2), get_left, set_left),
            compound_edit(1, 7, 0, "right", Some(3), get_right, set_right),
        ],
    );

    let mut affected = Vec::new();
    mov.for_each_affected_entity(&mut |entity| {
        affected.push((
            entity.descriptor_index,
            entity.entity_index,
            entity.variable_name.to_string(),
        ));
    });
    assert_eq!(
        affected,
        vec![(0, 4, "left".to_string()), (1, 7, "right".to_string())]
    );

    let signature = mov.tabu_signature(&director);
    let left_scope = crate::heuristic::r#move::metadata::MoveTabuScope::new(0, "left");
    let right_scope = crate::heuristic::r#move::metadata::MoveTabuScope::new(1, "right");
    assert!(signature
        .entity_tokens
        .contains(&left_scope.entity_token(4)));
    assert!(signature
        .entity_tokens
        .contains(&right_scope.entity_token(7)));
    assert!(signature
        .destination_value_tokens
        .contains(&left_scope.value_token(2)));
    assert!(signature
        .destination_value_tokens
        .contains(&right_scope.value_token(3)));
}

#[test]
fn sequential_move_checks_pins_in_each_child_descriptor() {
    let solution = CompoundSolution {
        left: vec![Some(0)],
        right: vec![Some(1)],
        pinned_right: Some(1),
        score: None,
    };
    let descriptor =
        SolutionDescriptor::new("CompoundSolution", TypeId::of::<CompoundSolution>())
            .with_entity(
                EntityDescriptor::new("Left", TypeId::of::<Option<usize>>(), "left")
                    .with_extractor(Box::new(EntityCollectionExtractor::new(
                        "Left",
                        "left",
                        |solution: &CompoundSolution| &solution.left,
                        |solution: &mut CompoundSolution| &mut solution.left,
                    ))),
            )
            .with_entity(
                EntityDescriptor::new("Right", TypeId::of::<Option<usize>>(), "right")
                    .with_extractor(Box::new(EntityCollectionExtractor::new(
                        "Right",
                        "right",
                        |solution: &CompoundSolution| &solution.right,
                        |solution: &mut CompoundSolution| &mut solution.right,
                    ))),
            );
    let director = ScoreDirector::simple(solution, descriptor, |solution, index| match index {
        0 => solution.left.len(),
        1 => solution.right.len(),
        _ => 0,
    });
    let left = ChangeMove::new(0, Some(2), get_left, set_left, 0, "left", 0);
    let right = ChangeMove::new(0, Some(3), get_right, set_right, 0, "right", 1);
    let signature = MoveTabuSignature::new(
        crate::heuristic::r#move::metadata::MoveTabuScope::new(0, "left"),
        &[],
        &[],
    );
    let composite =
        SequentialCompositeMoveRef::new(&left, &right, 0, &[0], "left", &signature, false);

    assert!(!crate::pinning::move_changes_pinned(&left, &director));
    assert!(crate::pinning::move_changes_pinned(&composite, &director));
    assert_eq!(director.working_solution().right, vec![Some(1)]);
}

#[test]
fn compound_scalar_rejects_noop_and_illegal_edits() {
    let solution = CompoundSolution {
        left: vec![Some(0)],
        right: vec![Some(1)],
        pinned_right: None,
        score: None,
    };
    let director = ScoreDirector::simple_zero(solution);
    let noop = CompoundScalarMove::new(
        "noop",
        vec![compound_edit(0, 0, 0, "left", Some(0), get_left, set_left)],
    );
    assert!(!noop.is_doable(&director));

    let illegal_edit = compound_edit(0, 0, 0, "left", Some(2), get_left, set_left)
        .with_value_is_legal(legal_to_three);
    let illegal = CompoundScalarMove::new("illegal", vec![illegal_edit]);
    assert!(!illegal.is_doable(&director));
}

#[test]
fn compound_move_lists_each_edited_entity_once_in_order() {
    let single = CompoundScalarMove::new(
        "test",
        vec![
            compound_edit(0, 4, 0, "left", Some(3), get_left, set_left),
            compound_edit(0, 4, 1, "right", Some(3), get_right, set_right),
        ],
    );
    assert_eq!(single.entity_indices(), &[4]);

    let several = CompoundScalarMove::new(
        "test",
        vec![
            compound_edit(0, 2, 0, "left", Some(3), get_left, set_left),
            compound_edit(0, 0, 0, "left", Some(3), get_left, set_left),
            compound_edit(0, 2, 1, "right", Some(3), get_right, set_right),
        ],
    );
    assert_eq!(several.entity_indices(), &[0, 2]);

    let empty = CompoundScalarMove::<CompoundSolution>::new("test", Vec::new());
    assert!(empty.entity_indices().is_empty());
}
