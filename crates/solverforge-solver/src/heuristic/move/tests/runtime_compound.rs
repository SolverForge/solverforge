use super::{index_entities, RuntimeScalarEdit};
use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::heuristic::selector::scalar_neighborhood::tests::slot;

#[test]
fn provider_indices_need_storage_only_for_distinct_rows() {
    let dynamic = slot();
    let edits = [3, 3, 1, 3, 2].map(|entity_index| RuntimeScalarEdit {
        slot: ScalarSlotRef::Dynamic(&dynamic),
        entity_index,
        to_value: Some(0),
    });
    for count in 0..=2 {
        assert_eq!(index_entities(&edits[..count]).capacity(), 0);
    }
    assert_eq!(index_entities(&edits), [1, 2, 3]);
}
