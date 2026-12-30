use super::SourceIndices;

#[test]
fn precedence_identity_keys_need_no_table_and_sparse_keys_keep_first_source() {
    let mut indices = SourceIndices::default();
    let keys = [0, 1, 2, 1, usize::MAX, 5, 3, usize::MAX];
    for (index, key) in keys.into_iter().enumerate() {
        indices.insert(index, key, keys.len());
        if index < 4 {
            assert_eq!(indices.suffix.capacity(), 0);
        }
        for probe in 0..=keys.len() {
            assert_eq!(
                indices.resolve(probe),
                keys[..=index].iter().position(|&k| k == probe)
            );
        }
    }
    assert_eq!(indices.resolve(usize::MAX), Some(4));
}
