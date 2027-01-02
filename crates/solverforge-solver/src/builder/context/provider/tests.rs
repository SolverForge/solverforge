use crate::builder::context::{
    scalar_access::ScalarSlotRef, ProviderStorage, RuntimeModel, VariableSlot,
};
use solverforge_core::domain::SolutionDescriptor;

use super::types::ProviderCandidateReason::{Host, Static};
use crate::builder::context::provider::types::RawProviderEdit;
use std::sync::Arc;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::SoftScore;

use crate::builder::context::{
    ProviderReasonArena, RawProviderCandidate, RuntimeScalarSlotId, ScalarVariableSlot, ValueSource,
};

type Slot = VariableSlot<ProviderTestSolution, usize, (), ()>;
fn freeze(
    variables: Vec<Slot>,
) -> Result<ProviderStorage<ProviderTestSolution, usize, (), ()>, String> {
    RuntimeModel::new(variables)
        .with_conflict_repairs(vec![crate::ConflictRepair::new("hard", |_, _| vec![])])
        .resolve_dynamic_descriptor_indexes(&SolutionDescriptor::new(
            "Test",
            std::any::TypeId::of::<ProviderTestSolution>(),
        ))
        .map(RuntimeModel::into_providers)
}

#[derive(Clone, Debug)]
struct ProviderTestSolution {
    score: Option<SoftScore>,
    first: Vec<Option<usize>>,
    second: Vec<Option<usize>>,
}

impl PlanningSolution for ProviderTestSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn first_count(solution: &ProviderTestSolution) -> usize {
    solution.first.len()
}

fn second_count(solution: &ProviderTestSolution) -> usize {
    solution.second.len()
}

fn first_get(solution: &ProviderTestSolution, row: usize, _variable: usize) -> Option<usize> {
    solution.first.get(row).copied().flatten()
}

fn second_get(solution: &ProviderTestSolution, row: usize, _variable: usize) -> Option<usize> {
    solution.second.get(row).copied().flatten()
}

fn first_set(
    solution: &mut ProviderTestSolution,
    row: usize,
    _variable: usize,
    value: Option<usize>,
) {
    solution.first[row] = value;
}

fn second_set(
    solution: &mut ProviderTestSolution,
    row: usize,
    _variable: usize,
    value: Option<usize>,
) {
    solution.second[row] = value;
}

fn first_slot() -> Slot {
    VariableSlot::Scalar(ScalarVariableSlot::new(
        0,
        0,
        "First",
        first_count,
        "value",
        first_get,
        first_set,
        ValueSource::CountableRange { from: 0, to: 3 },
        false,
    ))
}

fn second_slot() -> Slot {
    VariableSlot::Scalar(ScalarVariableSlot::new(
        1,
        0,
        "Second",
        second_count,
        "value",
        second_get,
        second_set,
        ValueSource::CountableRange { from: 0, to: 3 },
        false,
    ))
}

fn unqualified_value_edit() -> RawProviderEdit {
    RawProviderEdit {
        entity_class: None,
        variable_name: Arc::from("value"),
        entity_index: 0,
        to_value: Some(1),
    }
}

#[test]
fn grouped_access_keeps_only_member_hooks_and_distinguishes_candidates_from_legality() {
    let VariableSlot::Scalar(mut slot) = second_slot() else {
        unreachable!()
    };
    slot.variable_index = 3;
    slot.candidate_values = Some(|_, row, variable| {
        assert_eq!((row, variable), (1, 3));
        &[7, 2, 1]
    });
    let target = crate::ScalarTarget::from_descriptor_index(1, "value");
    let group = crate::ScalarGroupBinding::bind(
        crate::ScalarGroup::candidates("second", vec![target], |_, _| vec![]),
        std::slice::from_ref(&slot),
    );
    let member = &group.members()[0];
    assert!(std::mem::size_of_val(member) <= std::mem::size_of_val(&slot) + 4 * size_of::<usize>());
    let solution = ProviderTestSolution {
        score: None,
        first: vec![],
        second: vec![None, Some(1)],
    };
    assert_eq!(member.entity_count(&solution), 2);
    assert_eq!(member.current_value(&solution, 1), Some(1));
    assert!(member.candidates(&solution, 1, Some(2)).eq([7, 2]));
    assert!(!member.value_is_legal(&solution, 1, Some(7)));
    assert!(member.value_is_legal(&solution, 1, Some(0)));
    assert!(!member.value_is_legal(&solution, 1, None));
}

#[test]
fn assignment_members_borrow_the_inline_target() {
    use solverforge_core::domain::{EntityDescriptor, VariableDescriptor};
    use std::any::TypeId;

    let typed = || VariableDescriptor::genuine("value").with_usize_accessors(|_| None, |_, _| {});
    let descriptor = SolutionDescriptor::new("Test", TypeId::of::<ProviderTestSolution>())
        .with_entity(
            EntityDescriptor::new("First", TypeId::of::<usize>(), "first").with_variable(typed()),
        )
        .with_entity(
            EntityDescriptor::new("Second", TypeId::of::<Option<usize>>(), "second")
                .with_variable(VariableDescriptor::genuine("untyped"))
                .with_variable(typed()),
        );
    let VariableSlot::Scalar(mut slot) = second_slot() else {
        unreachable!()
    };
    slot.allows_unassigned = true;
    let target = crate::ScalarTarget::from_descriptor_index(1, "value");
    let group = crate::ScalarGroupBinding::bind(
        crate::ScalarGroup::assignment("second", target),
        std::slice::from_ref(&slot),
    );
    let model: RuntimeModel<ProviderTestSolution, usize, (), ()> =
        RuntimeModel::new(vec![first_slot(), VariableSlot::Scalar(slot)])
            .with_scalar_groups(vec![group])
            .resolve_dynamic_descriptor_indexes(&descriptor)
            .unwrap();
    let group = &model.scalar_groups()[0];
    assert_eq!(group.members().len(), 1);
    let assignment = group.assignment().unwrap();
    assert!(std::ptr::eq(&group.members()[0], assignment.target()));
    let bindings = crate::descriptor::collect_bindings(&descriptor);
    assert_eq!(bindings.len(), 2);
    assert_eq!(std::mem::size_of_val(&bindings[0]), 3 * size_of::<usize>());
    for (index, binding) in bindings.iter().enumerate() {
        assert_eq!(binding.binding_index, index);
        assert_eq!(binding.descriptor_index, index);
        assert_eq!(binding.variable_index, 0);
    }
    assert_eq!(
        assignment.target().construction_binding_index(),
        bindings[1].binding_index
    );
    assert!(model.assignment_group_covers_scalar_variable(&slot));
    assert!(std::ptr::eq(
        group.member_for_edit(&target.set(0, Some(1))).unwrap(),
        assignment.target()
    ));
}

#[test]
fn scalar_target_requires_a_unique_match_before_returning_a_slot() {
    let model = RuntimeModel::new(vec![first_slot(), second_slot()]);
    assert!(model.scalar_variable_target(None, Some("value")).is_err());
    let slot = model.scalar_variable_target(Some("Second"), None).unwrap();
    assert_eq!(slot.descriptor_index, 1);
    assert_eq!(slot.variable_name, "value");
}

#[test]
fn static_group_pull_overrides_only_requested_limits() {
    let binding = super::StaticScalarGroupProviderBinding {
        declared_index: 0,
        group_name: "second",
        declared_limits: crate::ScalarGroupLimits {
            value_candidate_limit: Some(3),
            group_candidate_limit: Some(4),
            max_moves_per_step: Some(5),
            max_augmenting_depth: Some(6),
            max_rematch_size: Some(7),
        },
        provider: |expected, limits| {
            assert_eq!(*expected, limits);
            vec![crate::ScalarCandidate::new("called", vec![])]
        },
    };
    let overridden = crate::ScalarGroupLimits {
        group_candidate_limit: Some(2),
        max_moves_per_step: Some(2),
        ..binding.declared_limits
    };
    assert_eq!(
        super::native::pull_static_group(&binding, &overridden, None, Some(2)).len(),
        1
    );
    assert_eq!(
        super::native::pull_static_group(&binding, &binding.declared_limits, None, None).len(),
        1
    );
}

#[test]
fn freeze_rejects_duplicate_scalar_coordinates() {
    let error = freeze(vec![first_slot(), first_slot()]).err().unwrap();
    assert_eq!(
        error,
        "runtime provider registry has duplicate scalar slot First.value"
    );
}

#[test]
fn freeze_retains_slot_storage_in_declaration_order() {
    let slots = vec![first_slot(), second_slot()];
    let original = slots
        .iter()
        .map(|slot| {
            let VariableSlot::Scalar(slot) = slot else {
                unreachable!()
            };
            std::ptr::from_ref(slot)
        })
        .collect::<Vec<_>>();
    let storage = freeze(slots).unwrap();
    for (i, payload) in original.into_iter().enumerate() {
        let ScalarSlotRef::Static(slot) = storage.frozen_slot(i) else {
            panic!()
        };
        assert_eq!(slot.descriptor_index, i);
        assert!(std::ptr::eq(payload, slot));
    }
}

#[test]
fn unqualified_name_resolves_in_allowed_model_order_not_global_first_match() {
    let first = first_slot();
    let second = second_slot();
    let VariableSlot::Scalar(slot) = &second else {
        unreachable!()
    };
    let allowed = vec![RuntimeScalarSlotId::from_static_slot(slot)];
    let resolver = freeze(vec![first, second]).unwrap();
    let solution = ProviderTestSolution {
        score: None,
        first: vec![Some(0)],
        second: vec![Some(0)],
    };

    let mut reasons = ProviderReasonArena::default();
    let resolved = resolver
        .resolve_and_normalize(
            &solution,
            vec![RawProviderCandidate {
                reason: Arc::from("candidate"),
                edits: vec![unqualified_value_edit()],
            }],
            &allowed,
            &mut reasons,
        )
        .unwrap();

    assert_eq!(resolved.len(), 1);
    let ScalarSlotRef::Static(second) = resolver.frozen_slot(1) else {
        panic!()
    };
    assert_eq!(resolved[0].edits[0].descriptor_index(), 1);
    assert!(matches!(
        &resolved[0].edits[0].slot,
        ScalarSlotRef::Static(slot) if std::ptr::eq(*slot, second) && slot.entity_type_name == "Second"
    ));
}

#[test]
fn aliases_resolve_before_duplicate_target_filtering() {
    let first = first_slot();
    let second = second_slot();
    let VariableSlot::Scalar(slot) = &second else {
        unreachable!()
    };
    let allowed = vec![RuntimeScalarSlotId::from_static_slot(slot)];
    let resolver = freeze(vec![first, second]).unwrap();
    let solution = ProviderTestSolution {
        score: None,
        first: vec![Some(0)],
        second: vec![Some(0)],
    };
    let qualified_alias = RawProviderEdit {
        entity_class: Some(Arc::from("Second")),
        ..unqualified_value_edit()
    };

    let mut reasons = ProviderReasonArena::default();
    let resolved = resolver
        .resolve_and_normalize(
            &solution,
            vec![RawProviderCandidate {
                reason: Arc::from("candidate"),
                edits: vec![unqualified_value_edit(), qualified_alias],
            }],
            &allowed,
            &mut reasons,
        )
        .unwrap();

    assert!(resolved.is_empty());
}

#[test]
fn host_and_static_reasons_share_one_label_owner() {
    let mut arena = ProviderReasonArena::default();
    let host: Arc<str> = Arc::from("shared");
    let origin = Arc::downgrade(&host);
    let id = arena.intern_candidate(Host(host));
    assert_eq!(origin.strong_count(), 1);
    assert_eq!(arena.intern_candidate(Static("shared")), id);
    let other = arena.intern_candidate(Static("other"));
    assert_eq!(arena.intern_candidate(Host(Arc::from("other"))), other);
    assert_eq!(arena.len(), 2);
    assert_eq!(arena.label(other), "other");
    assert_eq!(arena.label(id), "shared");
    assert_eq!(arena.label(id).as_ptr(), origin.as_ptr().cast::<u8>());
    drop(arena);
    assert_eq!(origin.strong_count(), 0);
}

#[test]
fn colliding_candidates_compare_ordered_edits_and_transfer_original_storage() {
    use super::resolver::NormalizedCandidates;
    use super::types::{ResolvedProviderCandidate, RuntimeScalarEdit};

    let storage = freeze(vec![first_slot(), second_slot()]).unwrap();
    let mut arena = ProviderReasonArena::default();
    let a = arena.intern_candidate(Static("a"));
    let b = arena.intern_candidate(Static("b"));
    let mut scope = NormalizedCandidates::default();
    let make = |reason, rows: &[(usize, usize, usize)]| ResolvedProviderCandidate {
        reason,
        edits: rows
            .iter()
            .map(|&(slot, entity_index, value)| RuntimeScalarEdit {
                slot: storage.frozen_slot(slot),
                entity_index,
                to_value: Some(value),
            })
            .collect(),
    };
    let rows = [(0, 0, 1), (1, 0, 2)];
    let first = make(a, &rows);
    let origin = first.edits.as_ptr();
    scope.insert_at(7, first);
    scope.insert_at(7, make(b, &rows));
    scope.insert_at(7, make(a, &[rows[1], rows[0]]));
    scope.insert_at(7, make(a, &[rows[0]]));
    scope.insert_at(7, make(a, &[rows[0], (1, 0, 1)]));
    scope.insert_at(7, make(a, &[rows[0], (1, 1, 2)]));
    scope.insert_at(7, make(a, &[rows[0], (0, 1, 2)]));
    scope.insert_at(7, make(a, &rows));
    assert_eq!(scope.counts.duplicate_filtered, 1);
    let candidates = scope.into_candidates();
    assert_eq!(candidates.len(), 7);
    assert_eq!(candidates[0].edits.as_ptr(), origin);
    assert_eq!(candidates[1].reason, b);
}
