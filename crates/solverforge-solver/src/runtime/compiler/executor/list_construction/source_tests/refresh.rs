use super::*;

#[test]
fn withdrawn_payload_requires_the_original_source_key() {
    let _guard = SOURCE_KEY_TEST_LOCK.lock().unwrap();
    let slot = keyed_slot();
    let slot = slot.access();
    let mut plan = KeyedPlan {
        score: None,
        elements: vec![KeyedPayload::new(73)],
        routes: vec![vec![]],
    };
    let mut source = RuntimeListSourceIndex::bind(&slot, &plan).unwrap();
    let RuntimeListElement::Static(value) = source.take(0) else {
        unreachable!()
    };
    plan.routes[0].push(value);
    let declaration = plan.elements.pop().unwrap();
    assert!(unassigned_from_current_assignment(&slot, &source, &plan)
        .unwrap()
        .is_empty());
    plan.routes[0].clear();
    for replacement in [None, Some(KeyedPayload::new(94))] {
        plan.elements.extend(replacement);
        assert_eq!(
            source.refresh(&slot, &plan),
            Err(ListConstructionKernelError::MissingDeclaredElement { source_index: 0 })
        );
    }
    plan.elements[0] = declaration;
    assert_eq!(source.refresh(&slot, &plan).unwrap(), [0]);
    assert!(matches!(
        source.element(0),
        RuntimeListElement::Static(KeyedPayload { key: 73, .. })
    ));
}
