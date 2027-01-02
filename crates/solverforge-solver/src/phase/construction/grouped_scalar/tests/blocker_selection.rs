use super::{first_blocker, Scan};
use crate::phase::control::GENERATION_POLL_INTERVAL as CHUNK;
use std::cell::Cell;

#[test]
fn interrupted_blocker_selection_is_not_an_empty_match() {
    let rows: Vec<_> = (0..3 * CHUNK).collect();
    for required in [true, false] {
        let reads = Cell::new(0);
        let matches = |row| {
            reads.set(reads.get() + 1);
            if row == 2 * CHUNK {
                required
            } else {
                !required
            }
        };
        let mut stop = || true;
        let mut scan = Scan::<_, CHUNK>::new(&mut stop);
        assert_eq!(first_blocker(&rows, required, matches, &mut scan), None);
        assert!(scan.cancelled);
        assert_eq!(reads.get(), CHUNK - 1);
        assert_eq!(
            first_blocker(&rows, required, matches, &mut || false),
            Some(Some(2 * CHUNK))
        );
        assert_eq!(
            first_blocker(&rows, required, |_| !required, &mut || false),
            Some(None)
        );
    }
}
