use super::super::super::leaf::{
    RuntimeNeighborhoodFlat, RuntimeNeighborhoodLeaf, RuntimeProviderNeighborhoodLeaf,
};
use super::super::super::lower::{RuntimeNeighborhoodComposition, RuntimeNeighborhoodState};
use super::*;
use crate::builder::selector::types::{CompositionView, SelectorCompositionNode as Node};

use crate::runtime::provider_cursor_tests::draws::{draws, pair_fixture};
use std::sync::atomic::Ordering;

mod pillar;
mod ruin;
mod stale_sibling;

#[test]
fn retained_callback_pair_borrows_one_sample_after_right_row_closes() {
    use crate::builder::context::scalar_access::ScalarSlotRef;
    let (tracked, access) = crate::heuristic::selector::scalar_neighborhood::tests::tracked_slot();
    let owners = std::sync::Arc::strong_count(&access);
    let (plan, registry, pulls) = pair_fixture(RuntimeScalarSlot::Dynamic(tracked));
    let ScalarSlotRef::Dynamic(payload) = registry.frozen_slot(0) else {
        panic!()
    };
    assert_eq!(std::sync::Arc::strong_count(&access), owners);
    let mut provider_state = ProviderExecutionState::default();
    let mut resources = provider_state.bind(&registry, Default::default());
    let mut director = scalar_director(vec![Some(0); 2], vec![0, 1, 2]);
    let mut graph = RuntimeNeighborhoodComposition::<Plan, usize, Meter, Meter>::new();
    let flat = |leaf, order| {
        Node::Flat(RuntimeNeighborhoodFlat::new(
            vec![leaf],
            UnionSelectionOrder::Sequential,
            order,
            None,
        ))
    };
    let left = graph.push(flat(
        RuntimeNeighborhoodLeaf::Scalar(compiled_leaf(Spec::Change {
            value_candidate_limit: None,
        })),
        SelectionOrder::Original,
    ));
    let right = graph.push(flat(
        RuntimeNeighborhoodLeaf::Provider(RuntimeProviderNeighborhoodLeaf::new(plan, false)),
        SelectionOrder::Random,
    ));
    graph.push(Node::Cartesian {
        left,
        right,
        require_hard_improvement: false,
    });
    let mut state = RuntimeNeighborhoodState::new(graph);
    let mut cursor = state.open_cursor_with_resources(&mut resources, &director, draws(2, [1, 1]));
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    let second = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(pulls.load(Ordering::SeqCst), 1);
    let storage = |candidate: CompositionView<
        '_,
        Plan,
        RuntimeNeighborhoodMove<'_, Plan, usize, Meter, Meter>,
    >| {
        let CompositionView::Sequential(pair) = candidate else {
            unreachable!()
        };
        let RuntimeNeighborhoodMove::Provider(draw) = pair.second() else {
            unreachable!()
        };
        assert!(
            matches!(draw.edit_slot(0), ScalarSlotRef::Dynamic(slot) if std::ptr::eq(*slot,payload))
        );
        assert_eq!(std::sync::Arc::strong_count(&access), owners);
        draw.storage().addr()
    };
    let original = storage(cursor.candidate(first).unwrap());
    assert_eq!(storage(cursor.candidate(second).unwrap()), original);
    assert!(cursor.release_candidate(second));
    assert!(cursor.candidate(second).is_none());
    let next = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    assert_eq!(pulls.load(Ordering::SeqCst), 2);
    assert_ne!(storage(cursor.candidate(next).unwrap()), original);
    assert_eq!(storage(cursor.candidate(first).unwrap()), original);
    let trial = cursor.candidate(first).unwrap();
    let undo = trial.do_move(&mut director);
    let scalar = RuntimeScalarSlot::Dynamic(slot());
    let values = |director: &ScoreDirector<Plan, ()>| {
        [0, 1].map(|i| {
            scalar
                .as_ref()
                .current_value(director.working_solution(), i)
        })
    };
    assert_eq!(values(&director), [Some(1), Some(2)]);
    trial.undo_move(&mut director, undo);
    drop(trial);
    assert_eq!(values(&director), [Some(0); 2]);
    let winner = cursor.take_candidate(first);
    assert!(cursor.candidate(first).is_none());
    drop(cursor);
    let RuntimeNeighborhoodMove::Sequential(pair) = &winner else {
        unreachable!()
    };
    let RuntimeNeighborhoodMove::Provider(mov) = &pair.children()[1] else {
        panic!("winner must own the sampled payload")
    };
    assert_eq!(mov.storage().addr(), original);
    assert!(
        matches!(mov.edit_slot(0), ScalarSlotRef::Dynamic(slot) if std::ptr::eq(*slot,payload))
    );
    assert_eq!(std::sync::Arc::strong_count(&access), owners);
    winner.do_move(&mut director);
    assert_eq!(values(&director), [Some(1), Some(2)]);
}
#[test]
fn retained_callback_left_prefix_survives_nested_rows_and_repeated_draws() {
    let (plan, registry, pulls) = pair_fixture(RuntimeScalarSlot::Dynamic(slot()));
    let mut provider_state = ProviderExecutionState::default();
    let mut resources = provider_state.bind(&registry, Default::default());
    let mut director = scalar_director(vec![Some(0); 2], vec![0, 1, 2]);
    let mut graph = RuntimeNeighborhoodComposition::<Plan, usize, Meter, Meter>::new();
    let flat = |leaf, order| {
        Node::Flat(RuntimeNeighborhoodFlat::new(
            vec![leaf],
            UnionSelectionOrder::Sequential,
            order,
            None,
        ))
    };
    let change = || {
        flat(
            RuntimeNeighborhoodLeaf::Scalar(compiled_leaf(Spec::Change {
                value_candidate_limit: None,
            })),
            SelectionOrder::Original,
        )
    };
    let provider = graph.push(flat(
        RuntimeNeighborhoodLeaf::Provider(RuntimeProviderNeighborhoodLeaf::new(plan, false)),
        SelectionOrder::Random,
    ));
    let b = graph.push(change());
    let b = graph.push(Node::Limited {
        selector: b,
        // The first pull is a no-op, followed by two distinct changes.
        selected_count_limit: 3,
    });
    let ab = graph.push(Node::Cartesian {
        left: provider,
        right: b,
        require_hard_improvement: true,
    });
    let c = graph.push(change());
    let c = graph.push(Node::Limited {
        selector: c,
        selected_count_limit: 1,
    });
    graph.push(Node::Cartesian {
        left: ab,
        right: c,
        require_hard_improvement: false,
    });
    let mut state = RuntimeNeighborhoodState::new(graph);
    let scalar = RuntimeScalarSlot::Dynamic(slot());
    let values = |d: &ScoreDirector<Plan, ()>| {
        [0, 1].map(|i| scalar.as_ref().current_value(d.working_solution(), i))
    };
    let mut cursor = state.open_cursor_with_resources(&mut resources, &director, draws(2, [1, 1]));
    let mut ids = Vec::new();
    let mut storage = None;
    while let Some(id) = cursor.next_candidate_with_resources(&mut director, &mut resources) {
        assert_eq!(values(&director), [Some(0); 2]);
        let CompositionView::Sequential(pair) = cursor.candidate(id).unwrap() else {
            unreachable!()
        };
        let RuntimeNeighborhoodMove::Provider(m) = pair.first() else {
            unreachable!()
        };
        let address = (m.storage(), m.entity_indices().as_ptr());
        assert_eq!(*storage.get_or_insert(address), address);
        assert!(pair.requires_hard_improvement());
        assert!(pair.is_doable_with_working_preview(&mut director));
        assert_eq!(values(&director), [Some(0); 2]);
        ids.push(id);
    }
    assert_eq!(pulls.load(Ordering::SeqCst), 1);
    assert_eq!(ids.len(), 4);
    let first = cursor
        .candidate(ids[0])
        .unwrap()
        .candidate_trace_identity()
        .unwrap();
    let second = cursor
        .candidate(ids[1])
        .unwrap()
        .candidate_trace_identity()
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(
        cursor.candidate(ids[2]).unwrap().candidate_trace_identity(),
        Some(first)
    );
    for i in [0, 3, 2] {
        assert!(cursor.release_candidate(ids[i]));
        assert!(!cursor.release_candidate(ids[i]));
        assert!(cursor.candidate(ids[i]).is_none());
    }
    let trial = cursor.candidate(ids[1]).unwrap();
    let signature = trial.tabu_signature(&director).into_owned();
    let undo = trial.do_move(&mut director);
    assert_eq!(values(&director), [Some(0), Some(2)]);
    trial.undo_move(&mut director, undo);
    drop(trial);
    assert_eq!(values(&director), [Some(0); 2]);
    let winner = cursor.take_candidate(ids[1]);
    assert!(cursor.candidate(ids[1]).is_none());
    drop(cursor);
    assert_eq!(winner.candidate_trace_identity(), Some(second));
    assert_eq!(*winner.tabu_signature(&director), signature);
    let RuntimeNeighborhoodMove::Sequential(outer) = &winner else {
        unreachable!()
    };
    let RuntimeNeighborhoodMove::Sequential(inner) = &outer.children()[0] else {
        unreachable!()
    };
    let RuntimeNeighborhoodMove::Provider(m) = &inner.children()[0] else {
        unreachable!()
    };
    assert_eq!(Some((m.storage(), m.entity_indices().as_ptr())), storage);
    let undo = winner.do_move(&mut director);
    assert_eq!(values(&director), [Some(0), Some(2)]);
    winner.undo_move(&mut director, undo);
    assert_eq!(values(&director), [Some(0); 2]);
}
#[test]
fn retained_callback_flat_releases_first_before_borrowing_second() {
    let (plan, registry, pulls) = pair_fixture(RuntimeScalarSlot::Dynamic(slot()));
    let mut provider_state = ProviderExecutionState::default();
    let mut resources = provider_state.bind(&registry, Default::default());
    let mut director = scalar_director(vec![Some(0); 2], vec![0, 1, 2]);
    let mut graph = RuntimeNeighborhoodComposition::<Plan, usize, Meter, Meter>::new();
    graph.push(Node::Flat(RuntimeNeighborhoodFlat::new(
        vec![RuntimeNeighborhoodLeaf::Provider(
            RuntimeProviderNeighborhoodLeaf::new(plan, false),
        )],
        UnionSelectionOrder::Sequential,
        SelectionOrder::Random,
        None,
    )));
    let mut state = RuntimeNeighborhoodState::new(graph);
    let mut cursor = state.open_cursor_with_resources(
        &mut resources,
        &director,
        draws(2, [1, 1]).with_move_signatures(false),
    );
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    let Some(CompositionView::Borrowed(crate::builder::selector::types::Resolved::Direct(
        RuntimeNeighborhoodMove::Provider(m),
    ))) = cursor.candidate(first)
    else {
        unreachable!()
    };
    let address = (m.storage(), m.entity_indices().as_ptr());
    assert!(cursor.release_candidate(first));
    assert!(!cursor.release_candidate(first));
    let second = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    assert_ne!(first, second);
    let Some(CompositionView::Borrowed(crate::builder::selector::types::Resolved::Direct(
        RuntimeNeighborhoodMove::Provider(m),
    ))) = cursor.candidate(second)
    else {
        unreachable!()
    };
    assert_eq!(address, (m.storage(), m.entity_indices().as_ptr()));
    cursor.apply_owned_candidate(second, &mut director);
    assert!(cursor.candidate(second).is_none());
    assert_eq!(
        RuntimeScalarSlot::Dynamic(slot())
            .as_ref()
            .current_value(director.working_solution(), 1),
        Some(2)
    );
    assert_eq!(pulls.load(Ordering::SeqCst), 1);
}
