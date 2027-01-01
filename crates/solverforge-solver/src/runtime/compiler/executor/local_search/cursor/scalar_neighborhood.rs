//! Compiled flat cursor attribution and retry at every observed stop point.
use super::super::leaf::ProviderExecutionState;
use super::*;
use crate::builder::RuntimeScalarSlot;
use crate::heuristic::selector::scalar_neighborhood::{
    spec::ScalarNeighborhoodSpec as Spec,
    tests::{scalar_director, slot, Plan},
    ScalarNeighborhoodLeaf,
};
use crate::heuristic::selector::DefaultCrossEntityDistanceMeter as Meter;
use crate::stats::choice::{Ledger, Observe};
use solverforge_config::{RecreateHeuristicType, UnionSelectionOrder};
use solverforge_scoring::ScoreDirector;

struct Control {
    polls: usize,
    stop: usize,
    ledger: Ledger,
}
impl Observe for Control {
    fn stopped(&mut self) -> bool {
        self.polls += 1;
        self.polls >= self.stop
    }
    fn ledger(&mut self) -> Option<&mut Ledger> {
        Some(&mut self.ledger)
    }
}

fn open<'a>(
    leaf: &'a ScalarNeighborhoodLeaf<RuntimeScalarSlot<Plan>>,
    director: &ScoreDirector<Plan, ()>,
) -> RuntimeNeighborhoodFlatCursor<'a, Plan, usize, Meter, Meter> {
    let context = MoveStreamContext::default().with_selection_order(SelectionOrder::Shuffled);
    let mut state = leaf.view().new_stream_state();
    let scalar = leaf
        .view()
        .open_cursor_with_stream_state(&mut state, director, context);
    let union = ResourceVecUnionMoveCursor::new(
        vec![RuntimeNeighborhoodLeafCursor::scalar(scalar)],
        UnionSelectionOrder::Sequential,
        context,
        vec![1],
    );
    RuntimeNeighborhoodFlatCursor::new(union, SelectionOrder::Shuffled, None, context)
}
fn ruin(moves_per_step: usize) -> Spec {
    Spec::RuinRecreate {
        min_ruin_count: 1,
        max_ruin_count: 1,
        moves_per_step,
        value_candidate_limit: None,
        recreate_heuristic_type: RecreateHeuristicType::FirstFit,
    }
}
fn compiled_leaf(
    spec: Spec,
) -> ScalarNeighborhoodLeaf<crate::builder::context::scalar_access::CompiledScalarSlot> {
    ScalarNeighborhoodLeaf::new(
        spec,
        crate::builder::context::scalar_access::CompiledScalarSlot(0),
        Some(17),
    )
}
fn leaf(spec: Spec) -> ScalarNeighborhoodLeaf<RuntimeScalarSlot<Plan>> {
    ScalarNeighborhoodLeaf::from_spec(spec, RuntimeScalarSlot::Dynamic(slot()), Some(17)).unwrap()
}

#[test]
fn nested_cartesian_ruin_reclaims_skipped_partial_and_live_streams() {
    use super::super::leaf::{RuntimeNeighborhoodFlat, RuntimeNeighborhoodLeaf};
    use super::super::lower::{RuntimeNeighborhoodComposition, RuntimeNeighborhoodState};
    use crate::builder::selector::types::SelectorCompositionNode as Node;
    use crate::heuristic::selector::seed::scoped_seed;
    use crate::stats::choice::Cost;
    use rand::rngs::SmallRng;

    struct StopAfter {
        cost: Cost,
        rows: u128,
    }
    impl Observe for StopAfter {
        fn stopped(&mut self) -> bool {
            self.cost.opens == 2 && self.cost.index_rows == self.rows
        }
        fn meter(&mut self) -> Option<&mut Cost> {
            Some(&mut self.cost)
        }
    }

    let flat = |spec| {
        Node::Flat(RuntimeNeighborhoodFlat::new(
            vec![RuntimeNeighborhoodLeaf::Scalar(compiled_leaf(spec))],
            UnionSelectionOrder::Sequential,
            SelectionOrder::Original,
            None,
        ))
    };
    let pair = |left, right| Node::Cartesian {
        left,
        right,
        require_hard_improvement: false,
    };
    let change = Spec::Change {
        value_candidate_limit: None,
    };
    let ruin = Spec::RuinRecreate {
        min_ruin_count: 3,
        max_ruin_count: 3,
        moves_per_step: 2,
        value_candidate_limit: None,
        recreate_heuristic_type: RecreateHeuristicType::FirstFit,
    };
    for nested_right in [false, true] {
        let mut graph = RuntimeNeighborhoodComposition::<Plan, usize, Meter, Meter>::new();
        let a = graph.push(flat(change));
        let b = graph.push(flat(change));
        let r = graph.push(flat(ruin));
        if nested_right {
            let inner = graph.push(pair(b, r));
            graph.push(pair(a, inner));
        } else {
            let inner = graph.push(pair(a, b));
            graph.push(pair(inner, r));
        }
        let mut state = RuntimeNeighborhoodState::new(graph);
        let mut director = scalar_director(vec![Some(0); 7], vec![0, 1, 2]);
        let registry = crate::RuntimeModel::new(vec![crate::VariableSlot::DynamicScalar(slot())])
            .into_providers();
        let mut provider_state = ProviderExecutionState::default();
        let seed = scoped_seed(Some(17), 0, "value", "scalar_ruin_recreate_move_selector").unwrap();
        let mut rng = SmallRng::seed_from_u64(seed);
        // Independent eager reference: two complete batches for every open,
        // even when cancelled before the first swap or in the middle of one.
        let mut reference = || {
            std::array::from_fn::<_, 2, _>(|_| {
                let mut permutation = [0, 1, 2, 3, 4, 5, 6];
                for i in 0..3 {
                    permutation.swap(i, rng.random_range(i..7));
                }
                [permutation[0], permutation[1], permutation[2]]
            })
        };
        for rows in [0, 8] {
            let mut resources = provider_state.bind(&registry, Default::default());
            let mut cursor = state.open_cursor_with_resources(
                &mut resources,
                &director,
                MoveStreamContext::default(),
            );
            let mut stop = StopAfter {
                cost: Cost::default(),
                rows,
            };
            assert!(cursor
                .pull_observed(&mut director, &mut resources, &mut stop)
                .is_none());
            assert_eq!((stop.cost.opens, stop.cost.index_rows), (2, rows));
            reference();
        }
        for _ in 0..2 {
            let mut resources = provider_state.bind(&registry, Default::default());
            let mut cursor = state.open_cursor_with_resources(
                &mut resources,
                &director,
                MoveStreamContext::default(),
            );
            for _ in 0..3 {
                let expected = reference();
                let id = cursor
                    .next_candidate_with_resources(&mut director, &mut resources)
                    .unwrap();
                let RuntimeNeighborhoodMove::Sequential(outer) = cursor.take_candidate(id) else {
                    unreachable!()
                };
                let right = &outer.children()[1];
                let last = match right {
                    RuntimeNeighborhoodMove::Sequential(inner) => &inner.children()[1],
                    _ => right,
                };
                assert_eq!(last.entity_indices(), expected[0]);
            }
            // With a left-nested product, leave a live right leaf for step drop.
            if !nested_right {
                let id = cursor
                    .next_candidate_with_resources(&mut director, &mut resources)
                    .unwrap();
                assert!(cursor.release_candidate(id));
                reference();
            }
        }
    }
}

#[test]
fn rejected_batches_charge_one_failed_pull_and_no_reward() {
    let mut director = scalar_director(vec![Some(1)], vec![]);
    let registry = crate::RuntimeModel::new(Vec::new()).into_providers();
    let mut provider_state = ProviderExecutionState::default();
    for batches in [1, 5] {
        let mut resources = provider_state.bind(&registry, Default::default());
        let leaf = leaf(ruin(batches));
        let mut cursor = open(&leaf, &director);
        let mut ledger = Ledger::new(vec![vec![0]], 1);
        assert!(cursor
            .pull_observed(&mut director, &mut resources, &mut ledger)
            .is_none());
        ledger.close_window(true);
        let row = &ledger.report.nodes[0][0];
        // Current value and empty domain; each batch tests assignment,
        // required assignment and recreatability after its repair probe.
        assert_eq!(row.work.probes, 2 + 4 * batches as u128);
        assert_eq!(
            (row.attempts, row.failed, row.committed, row.direct_gain),
            (1, 1, 0, 0)
        );
        assert_eq!((row.work.scores, row.work.endpoints), (0, 0));
    }
}

#[test]
fn suppressed_child_charges_probes_without_publishing_a_turn() {
    let mut director = scalar_director(vec![Some(1)], vec![]);
    let registry = crate::RuntimeModel::new(Vec::new()).into_providers();
    let mut provider_state = ProviderExecutionState::default();
    let mut resources = provider_state.bind(&registry, Default::default());
    let leaf = leaf(ruin(5));
    let mut cursor = open(&leaf, &director);
    let mut ledger = Ledger::new(vec![vec![0]], 1);
    let mut control = crate::stats::choice::ControlOnly(&mut ledger);
    assert!(cursor
        .pull_observed(&mut director, &mut resources, &mut control)
        .is_none());
    ledger.close_window(true);
    assert_eq!(ledger.meter.probes, 22);
    assert_eq!(ledger.report.nodes[0][0].attempts, 0);
}

#[test]
fn row_domain_is_charged_at_load_not_again_at_yield() {
    let mut director = scalar_director(vec![Some(0)], vec![1, 2, 3]);
    let registry = crate::RuntimeModel::new(Vec::new()).into_providers();
    let mut provider_state = ProviderExecutionState::default();
    let mut resources = provider_state.bind(&registry, Default::default());
    let leaf = leaf(Spec::Change {
        value_candidate_limit: Some(2),
    });
    let mut cursor = open(&leaf, &director);
    let mut ledger = Ledger::new(vec![vec![0]], 1);
    for _ in 0..2 {
        let id = cursor
            .pull_observed(&mut director, &mut resources, &mut ledger)
            .unwrap();
        assert!(cursor.release_candidate(id));
        ledger.close_window(true);
        assert_eq!(ledger.report.nodes[0][0].work.probes, 4);
    }
    assert!(cursor
        .pull_observed(&mut director, &mut resources, &mut ledger)
        .is_none());
}

#[test]
fn flat_candidate_borrows_the_stored_leaf_move() {
    let mut director = scalar_director(vec![Some(0), Some(1)], vec![0, 1, 2]);
    let registry = crate::RuntimeModel::new(Vec::new()).into_providers();
    let mut provider_state = ProviderExecutionState::default();
    let mut resources = provider_state.bind(&registry, Default::default());
    let leaf = leaf(Spec::Change {
        value_candidate_limit: None,
    });
    let mut cursor = open(&leaf, &director);
    let id = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    let child = &cursor.inner.child_cursors_mut()[0];
    let first = CandidateId::new(0);
    let stored = child.store.get(first).unwrap();
    assert!(std::ptr::eq(stored, child.candidate(first).unwrap()));
    let address = std::ptr::from_ref(stored);
    let candidate = cursor.candidate(id).unwrap();
    assert_eq!(address, std::ptr::from_ref(candidate));
    let identity = candidate.candidate_trace_identity().unwrap();
    let winner = cursor.take_candidate(id);
    assert_eq!(winner.candidate_trace_identity(), Some(identity));
    assert!(cursor.candidate(id).is_none());
}

#[test]
fn interrupted_generation_retries_the_same_seeded_stream() {
    let mut director = scalar_director(vec![Some(0), Some(0), Some(1), Some(1)], vec![0, 1, 2]);
    let registry = crate::RuntimeModel::new(Vec::new()).into_providers();
    let mut provider_state = ProviderExecutionState::default();
    for spec in [
        Spec::Change {
            value_candidate_limit: None,
        },
        Spec::Swap,
        Spec::NearbyChange {
            max_nearby: 3,
            value_candidate_limit: None,
        },
        Spec::NearbySwap { max_nearby: 3 },
        Spec::PillarChange {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
            value_candidate_limit: None,
        },
        Spec::PillarSwap {
            minimum_sub_pillar_size: 0,
            maximum_sub_pillar_size: 0,
        },
        ruin(7),
    ] {
        let leaf = leaf(spec);
        let mut run = |stop| {
            let mut resources = provider_state.bind(&registry, Default::default());
            let mut cursor = open(&leaf, &director);
            let mut control = Control {
                polls: 0,
                stop,
                ledger: Ledger::new(vec![vec![0]], 1),
            };
            let mut trace = Vec::new();
            if stop != usize::MAX {
                assert!(
                    cursor
                        .pull_observed(&mut director, &mut resources, &mut control)
                        .is_none(),
                    "{spec:?} poll {stop}"
                );
                control.stop = usize::MAX;
            }
            let id = cursor
                .pull_observed(&mut director, &mut resources, &mut control)
                .unwrap();
            let polls = control.polls;
            assert!(control.ledger.meter.probes > 0);
            trace.push(
                cursor
                    .take_candidate(id)
                    .candidate_trace_identity()
                    .unwrap(),
            );
            while let Some(id) = cursor.next_candidate_with_resources(&mut director, &mut resources)
            {
                trace.push(
                    cursor
                        .take_candidate(id)
                        .candidate_trace_identity()
                        .unwrap(),
                );
            }
            (trace, polls)
        };
        let (expected, polls) = run(usize::MAX);
        for stop in 1..=polls {
            assert_eq!(run(stop).0, expected, "{spec:?} poll {stop}");
        }
    }
}

mod retained;
