use super::{source_positions, GENERATION_POLL_INTERVAL as CHUNK};

#[test]
fn sparse_frontier_interrupts_source_setup_before_reading_any_duration() {
    assert!(source_positions(usize::MAX, &mut || true).is_none());
    let mut polls = 0;
    assert!(source_positions(4 * CHUNK + 1, &mut || {
        polls += 1;
        polls == 3
    })
    .is_none());
    assert_eq!(polls, 3);
    for count in [0, 1, CHUNK, CHUNK + 1, 4 * CHUNK + 1] {
        let positions = source_positions(count, &mut || false).unwrap();
        assert_eq!(positions, vec![usize::MAX; count]);
    }
}
