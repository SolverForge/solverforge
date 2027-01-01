use super::*;

#[test]
fn compacted_pairs_preserve_earlier_winners_and_reject_reused_slots() {
    let mut pairs = PairIndex::default();
    let first = pairs.push(Handle::Pair(7));
    let mut held = pairs.push(Handle::Pair(0));
    for i in 1..=4096 {
        let next = pairs.push(Handle::Pair(i % 2));
        assert_eq!(next.index(), i + 1);
        assert!(matches!(pairs.remove(held), Some(Handle::Pair(slot)) if slot == (i - 1) % 2));
        assert!(pairs.position(held).is_none());
        assert!(pairs.remove(held).is_none());
        assert_eq!(pairs.entries[pairs.position(first).unwrap()].1, 7);
        assert!(pairs.entries.capacity() <= 16);
        held = next;
    }
    assert!(matches!(pairs.remove(held), Some(Handle::Pair(0))));
    assert!(matches!(pairs.remove(first), Some(Handle::Pair(7))));
    assert!(pairs.entries.is_empty());
    assert_eq!(pairs.retired, 0);
    let replacement = pairs.push(Handle::Pair(7));
    assert!(pairs.position(first).is_none());
    assert!(pairs.position(replacement).is_some());
}
