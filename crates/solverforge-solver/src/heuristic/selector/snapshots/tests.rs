use super::SnapshotStore;
use std::cell::Cell;

struct Payload<'a>(&'a Cell<usize>, usize);

impl Drop for Payload<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn earlier_openings_survive_appends_and_expire_at_step_exit() {
    let drops = Cell::new(0);
    {
        let mut store = SnapshotStore::default();
        let mut step = store.writer();
        let first = step.push(Payload(&drops, 7));
        for i in 1..8192 {
            let current = step.push(Payload(&drops, i));
            assert_eq!(current.1, i);
            assert_eq!(first.1, 7);
        }
        assert_eq!(drops.get(), 0);
    }
    assert_eq!(drops.get(), 8192);
    let mut store = SnapshotStore::default();
    let mut next = store.writer();
    next.push(Payload(&drops, 9));
    drop(store);
    assert_eq!(drops.get(), 8193);
}
