use super::{MoveStreamContext, PlacementStream};

#[test]
fn canonical_spilled_placements_use_only_the_gap_buffer() {
    let mut stream = PlacementStream::new(6, 1, None, 7);
    let context = MoveStreamContext::default();
    for skipped in (0..=6).rev() {
        assert!(stream.advance(context));
        assert!(stream.values.spilled());
        assert!(stream.offsets.is_empty());
        assert!(!stream.offsets.spilled());
        assert!(stream.positions().eq((0..=6).filter(|&i| i != skipped)));
        assert_eq!(stream.at_end(), skipped == 0);
    }
    assert!(!stream.advance(context));
}
