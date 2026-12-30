use crate::builder::context::{
    scalar_access::ScalarSlotRef, ProviderStorage, RuntimeModel, VariableSlot,
};
use solverforge_core::domain::SolutionDescriptor;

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
