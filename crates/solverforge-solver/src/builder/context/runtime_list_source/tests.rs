use super::*;

struct Payload(usize);
struct Keys;

impl ListSourceAccess<[usize; 4]> for Keys {
    type Element = Payload;

    fn element_count(&self, values: &[usize; 4]) -> usize {
        values.len()
    }

    fn index_to_element(&self, values: &[usize; 4], index: usize) -> Option<Payload> {
        values.get(index).copied().map(Payload)
    }

    fn element_source_key(&self, _: &[usize; 4], element: &Payload) -> usize {
        element.0
    }

    fn assigned_elements(&self, _: &[usize; 4]) -> Vec<Payload> {
        panic!("key validation must not read payloads")
    }
}

#[test]
fn sparse_suffix_preserves_declaration_order_and_detects_collisions() {
    let source = RuntimeListSourceIndex::bind(&Keys, &[0, 3, usize::MAX, 1]).unwrap();
    assert_eq!(source.source_index_by_key.len(), 3);
    assert_eq!(source.source_index_for_key(2), None);
    assert_eq!(source.source_index_for_key(3), Some(1));
    assert_eq!(source.source_index_for_key(1), Some(3));
    assert_eq!(
        source.unassigned_count_from_keys([usize::MAX, 0]).unwrap(),
        2
    );
    assert!(matches!(
        RuntimeListSourceIndex::bind(&Keys, &[0, 3, usize::MAX, 3]),
        Err(ListConstructionKernelError::DuplicateDeclaredElement {
            first_source_index: 1,
            duplicate_source_index: 3,
        })
    ));
}
