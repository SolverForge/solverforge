use super::*;
use crate::stats::choice::{Cost, Observe};
use solverforge_config::SelectionOrder;

pub(in crate::runtime) fn draws(len: usize, expected: [usize; 2]) -> MoveStreamContext {
    (0..4096)
        .map(|seed| {
            MoveStreamContext::new(7, seed, None).with_selection_order(SelectionOrder::Random)
        })
        .find(|context| [0, 1].map(|i| context.selection_index(i, len, 0)) == expected)
        .expect("seed for requested draws")
}

#[derive(Default)]
struct Work {
    cost: Cost,
    cancel: bool,
}

impl Observe for Work {
    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.cost)
    }

    fn stopped(&mut self) -> bool {
        self.cancel
    }
}

#[test]
fn callback_draws_share_storage_and_release_independent_occurrences() {
    let scalar = slot();
    let plan = callback_group_plan_with_limit(scalar.as_ref().id(), Some(2));
    let (registry, pulls) = registry_for(scalar);
    let mut solution = CursorSolution {
        score: None,
        values: vec![Some(0)],
    };
    let mut reasons = ProviderReasonArena::default();
    let mut counts = ConflictRepairCounts::default();
    SOLUTION_CLONES.with(|count| count.set(0));
    for (run, order) in [[1, 1], [0, 0], [1, 0]].into_iter().enumerate() {
        solution.values[0] = Some(0);
        let mut cursor = RuntimeProviderCursor::new(&plan, &[], draws(2, order), false);
        let mut work = Work::default();
        let mut next =
            || cursor.next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work);
        let first = next().unwrap();
        let second = next().unwrap();
        assert_ne!(first, second);
        assert!(next().is_none());
        assert_eq!(work.cost.probes, 2);
        assert_eq!(pulls.load(Ordering::SeqCst), run + 1);
        let original = cursor.storage(first).unwrap();
        let retained = cursor.storage(second).unwrap();
        assert_eq!(original == retained, order[0] == order[1]);
        assert!(cursor.release(first));
        assert!(!cursor.release(first));
        assert!(cursor.storage(first).is_none());
        assert_eq!(cursor.storage(second), Some(retained));
        let winner = cursor.take_candidate(second);
        assert!(cursor.storage(second).is_none());
        drop(cursor);
        assert_eq!(winner.storage(), retained);
        solution.values[0] = Some(order[1] + 1);
        assert!(!winner.is_doable_on(&solution));
        solution.values[0] = Some(0);
        assert!(winner.is_doable_on(&solution));
    }
    assert_eq!(SOLUTION_CLONES.with(|count| count.get()), 0);
}

#[test]
fn releasing_first_draw_before_next_pull_preserves_the_sample() {
    let scalar = slot();
    let plan = callback_group_plan_with_limit(scalar.as_ref().id(), Some(2));
    let (registry, pulls) = registry_for(scalar);
    let mut reasons = ProviderReasonArena::default();
    let mut counts = ConflictRepairCounts::default();
    for value in [Some(0), Some(1)] {
        let solution = CursorSolution {
            score: None,
            values: vec![value],
        };
        let mut cursor = RuntimeProviderCursor::new(&plan, &[], draws(2, [0, 0]), false);
        let mut work = Work::default();
        let first =
            cursor.next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work);
        assert_eq!(work.cost.probes, 2);
        if value == Some(1) {
            assert!(
                first.is_none(),
                "a repeated no-op must not resample the other source"
            );
            continue;
        }
        let first = first.unwrap();
        let original = cursor.storage(first).unwrap();
        assert!(cursor.release(first));
        let next = cursor
            .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
            .unwrap();
        assert_ne!(first, next);
        assert_eq!(cursor.storage(next), Some(original));
        assert_eq!(cursor.take_candidate(next).storage(), original);
    }
    assert_eq!(pulls.load(Ordering::SeqCst), 2);
    assert_eq!(counts, ConflictRepairCounts::default());
}

fn repairs(_: &CursorSolution, _: RepairLimits) -> Vec<RepairCandidate<CursorSolution>> {
    let target = ScalarTarget::from_descriptor_index(0, "worker");
    vec![
        RepairCandidate::new("bad row", vec![target.set(99, Some(1))]),
        RepairCandidate::new("empty", vec![]),
        RepairCandidate::new("two", vec![target.set(0, Some(2))]),
        RepairCandidate::new("one", vec![target.set(0, Some(1))]),
    ]
}

#[test]
fn repair_draws_cap_before_normalization_and_never_resample_drops() {
    let scalar = slot();
    let constraints = ["hard_constraint".to_string()];
    let plan = static_repair_plan(scalar.as_ref().id());
    let registry = RuntimeProviderRegistry::default();
    let registry = freeze(
        registry,
        scalar,
        vec![],
        &[ConflictRepair::new("hard_constraint", repairs)],
    );
    let solution = CursorSolution {
        score: None,
        values: vec![Some(0)],
    };
    for (order, expected, duplicate, illegal) in [
        ([3, 3], vec!["one"], 1, 0),
        ([1, 1], vec![], 0, 2),
        ([3, 2], vec!["one", "two"], 0, 0),
        ([1, 2], vec!["two"], 0, 1),
    ] {
        let mut reasons = ProviderReasonArena::default();
        let mut counts = ConflictRepairCounts::default();
        let mut work = Work::default();
        let mut cursor = RuntimeProviderCursor::new(&plan, &constraints, draws(4, order), false);
        let mut labels = Vec::new();
        while let Some(id) =
            cursor.next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
        {
            labels.push(
                reasons
                    .label(cursor.take_candidate(id).reason_id())
                    .to_owned(),
            );
        }
        assert_eq!(labels, expected);
        assert_eq!(work.cost.probes, 2);
        assert_eq!(
            counts,
            ConflictRepairCounts {
                provider_generated: 4,
                duplicate_filtered: duplicate,
                illegal_filtered: illegal,
                exposed: expected.len() as u64,
                not_doable_filtered: 0,
            }
        );
    }
}

#[test]
fn cancelled_group_does_not_retry_until_reopened() {
    let scalar = slot();
    let plan = static_group_plan(scalar.as_ref().id());
    let RuntimeScalarSlot::Static(ref slot) = scalar else {
        unreachable!()
    };
    let group = ScalarGroupBinding::bind(
        ScalarGroup::candidates(
            "group",
            vec![ScalarTarget::from_descriptor_index(0, "worker")],
            |_, _| {
                let target = ScalarTarget::from_descriptor_index(0, "worker");
                vec![
                    ScalarCandidate::new("bad", vec![target.set(99, Some(1))]),
                    ScalarCandidate::new("valid", vec![target.set(0, Some(1))]),
                ]
            },
        ),
        std::slice::from_ref(slot),
    );
    let registry = RuntimeProviderRegistry::default();
    let registry = freeze(registry, scalar, vec![group], &[]);
    let solution = CursorSolution {
        score: None,
        values: vec![Some(0)],
    };
    let mut reasons = ProviderReasonArena::default();
    let mut counts = ConflictRepairCounts::default();
    let mut work = Work {
        cancel: true,
        ..Work::default()
    };
    let mut cursor = RuntimeProviderCursor::new(&plan, &[], draws(2, [1, 1]), false);
    assert!(cursor
        .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
        .is_none());
    work.cancel = false;
    assert!(cursor
        .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
        .is_none());
    assert_eq!(work.cost.probes, 0);
    let mut cursor = RuntimeProviderCursor::new(&plan, &[], draws(2, [1, 1]), false);
    let id = cursor
        .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
        .unwrap();
    assert_eq!(
        reasons.label(cursor.take_candidate(id).reason_id()),
        "valid"
    );
    assert!(cursor
        .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
        .is_none());
    assert_eq!(work.cost.probes, 2);
}

#[test]
#[should_panic(expected = "entity_index `99` is out of bounds")]
fn drawn_invalid_repair_fails_before_exposing_a_valid_prefix() {
    let scalar = slot();
    let constraints = ["hard_constraint".to_string()];
    let plan = static_repair_plan(scalar.as_ref().id());
    let registry = RuntimeProviderRegistry::default();
    let registry = freeze(
        registry,
        scalar,
        vec![],
        &[ConflictRepair::new("hard_constraint", repairs)],
    );
    let solution = CursorSolution {
        score: None,
        values: vec![Some(0)],
    };
    let mut cursor = RuntimeProviderCursor::new(&plan, &constraints, draws(4, [2, 0]), false);
    cursor.next_candidate(
        &solution,
        &registry,
        &mut ProviderReasonArena::default(),
        &mut ConflictRepairCounts::default(),
        &mut (),
    );
}

#[test]
fn provider_cursor_lends_the_activation_solution_without_snapshotting() {
    let scalar = slot();
    let allowed_slot = scalar.as_ref().id();
    let (registry, pulls) = registry_for(scalar);
    let plan = callback_group_plan(allowed_slot);
    let solution = CursorSolution {
        score: None,
        values: vec![Some(0)],
    };
    SOLUTION_CLONES.with(|count| count.set(0));
    let mut cursor = RuntimeProviderCursor::new(&plan, &[], MoveStreamContext::default(), false);
    let mut reasons = ProviderReasonArena::default();
    let mut counts = ConflictRepairCounts::default();
    let id = cursor
        .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut ())
        .expect("candidate");
    let mov = cursor.take_candidate(id);
    assert_eq!(pulls.load(Ordering::SeqCst), 1);
    assert_eq!(reasons.label(mov.reason_id()), "candidate");
    assert_eq!(solution.values, vec![Some(0)]);
    assert_eq!(SOLUTION_CLONES.with(|count| count.get()), 0);
}

use crate::heuristic::selector::scalar_neighborhood::tests::Plan;

fn registry_for(
    scalar: RuntimeScalarSlot<CursorSolution>,
) -> (Providers<CursorSolution>, Arc<AtomicUsize>) {
    let (registry, pulls) = callbacks();
    (freeze(registry, scalar, vec![], &[]), pulls)
}
fn callbacks<S: PlanningSolution + 'static>() -> (RuntimeProviderRegistry<S>, Arc<AtomicUsize>)
where
    CountingGroupProvider: RuntimeHostCompoundProvider<S>,
{
    let pulls = Arc::new(AtomicUsize::new(0));
    let registry = host_registry(
        CountingGroupProvider {
            pulls: Arc::clone(&pulls),
        },
        None,
    );
    (registry, pulls)
}

pub(in crate::runtime) fn host_registry<S: 'static>(
    host: impl RuntimeHostCompoundProvider<S> + 'static,
    repair: Option<Arc<[Arc<str>]>>,
) -> RuntimeProviderRegistry<S> {
    use crate::builder::context::provider::types::RuntimeConflictRepairProviderBinding;
    let callback = Arc::new(host);
    let (groups, repairs) = match repair {
        None => (
            vec![RuntimeScalarGroupProviderBinding {
                declared_index: 0,
                group_name: Arc::from("callbacks"),
                callback,
            }],
            vec![],
        ),
        Some(declared_constraints) => (
            vec![],
            vec![RuntimeConflictRepairProviderBinding {
                declared_index: 0,
                declared_constraints,
                callback,
            }],
        ),
    };
    RuntimeProviderRegistry::new(groups, repairs, Arc::new(PanicBoundary)).unwrap()
}

impl RuntimeHostCompoundProvider<Plan> for CountingGroupProvider {
    fn pull(&self, _: &Plan, _: RuntimeProviderLimits) -> Vec<RawProviderCandidate> {
        self.pulls.fetch_add(1, Ordering::SeqCst);
        [1, 2]
            .into_iter()
            .map(|value| RawProviderCandidate {
                reason: "candidate".into(),
                edits: vec![RawProviderEdit {
                    entity_class: None,
                    variable_name: "value".into(),
                    entity_index: 1,
                    to_value: Some(value),
                }],
            })
            .collect()
    }
}

pub(in crate::runtime) fn pair_fixture(
    scalar: RuntimeScalarSlot<Plan>,
) -> (CompiledProviderPlan, Providers<Plan>, Arc<AtomicUsize>) {
    let plan = callback_group_plan_with_limit(scalar.as_ref().id(), Some(2));
    let (registry, pulls) = callbacks();
    let RuntimeScalarSlot::Dynamic(slot) = scalar else {
        panic!()
    };
    let model = RuntimeModel::new(vec![VariableSlot::DynamicScalar(slot)])
        .with_runtime_provider_registry(registry);
    let VariableSlot::DynamicScalar(payload) = &model.variables()[0] else {
        panic!()
    };
    let original = std::ptr::from_ref(payload);
    let storage = model
        .resolve_dynamic_descriptor_indexes(
            &crate::heuristic::selector::scalar_neighborhood::tests::descriptor(),
        )
        .unwrap()
        .into_providers();
    let ScalarSlotRef::Dynamic(frozen) = storage.frozen_slot(0) else {
        panic!()
    };
    assert!(std::ptr::eq(original, frozen));
    (plan, storage, pulls)
}

#[test]
fn static_repair_dedup_spans_pulls_including_filtered_no_ops() {
    let scalar = slot();
    let constraints = ["hard_constraint".to_string(), "hard_constraint".to_string()];
    let mut plan = static_repair_plan(scalar.as_ref().id());
    let ProviderSchedule::Repair {
        max_matches_per_step,
        ..
    } = &mut plan.schedule
    else {
        unreachable!()
    };
    *max_matches_per_step = 2;
    let registry = freeze(
        RuntimeProviderRegistry::default(),
        scalar,
        vec![],
        &[ConflictRepair::new("hard_constraint", |_, _| {
            let target = ScalarTarget::from_descriptor_index(0, "worker");
            vec![
                RepairCandidate::new("same", vec![target.set(0, Some(1))]),
                RepairCandidate::new("same", vec![target.set(0, Some(2))]),
            ]
        })],
    );
    let solution = CursorSolution {
        score: None,
        values: vec![Some(1)],
    };
    let mut cursor = RuntimeProviderCursor::new(
        &plan,
        &constraints,
        MoveStreamContext::default().with_selection_order(SelectionOrder::Original),
        false,
    );
    let mut reasons = ProviderReasonArena::default();
    let mut counts = ConflictRepairCounts::default();
    let mut work = Work::default();
    let id = cursor
        .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
        .unwrap();
    let original = cursor.storage(id).unwrap();
    assert!(cursor
        .next_candidate(&solution, &registry, &mut reasons, &mut counts, &mut work)
        .is_none());
    let winner = cursor.take_candidate(id);
    assert_eq!(winner.storage(), original);
    assert!(winner.is_doable_on(&solution));
    assert_eq!(work.cost.probes, 4);
    assert_eq!(
        counts,
        ConflictRepairCounts {
            provider_generated: 4,
            duplicate_filtered: 2,
            illegal_filtered: 0,
            not_doable_filtered: 1,
            exposed: 1,
        }
    );
}
