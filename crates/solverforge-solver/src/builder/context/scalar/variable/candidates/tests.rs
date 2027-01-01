use super::{CandidateValues, GENERATION_POLL_INTERVAL};

#[test]
fn streamed_membership_uses_only_the_remaining_source() {
    let mut keys = [7; GENERATION_POLL_INTERVAL + 2];
    keys[0] = 9;
    keys[GENERATION_POLL_INTERVAL + 1] = 42;
    let mut values = CandidateValues::Slice(&keys);
    assert_eq!(values.next(), Some(9));
    assert_eq!(values.len(), keys.len() - 1);
    assert!(std::ptr::eq(values.as_slice().unwrap(), &keys[1..]));
    assert_eq!(values.contains_observed(42, || true), None);
    assert_eq!(values.contains_observed(42, || false), Some(true));
    assert_eq!(values.contains_observed(9, || false), Some(false));
    assert!(values.eq(keys[1..].iter().copied()));

    let mut range = CandidateValues::Range(1..usize::MAX);
    assert_eq!(range.next(), Some(1));
    assert_eq!(range.len(), usize::MAX - 2);
    assert_eq!(range.as_range(), Some(&(2..usize::MAX)));
    assert_eq!(range.contains_observed(1, || panic!()), Some(false));
    assert_eq!(
        range.contains_observed(usize::MAX - 1, || panic!()),
        Some(true)
    );
}
