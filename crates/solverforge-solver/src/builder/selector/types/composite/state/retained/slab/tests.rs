use super::Slab;
use std::cell::Cell;

struct Opening<'a> {
    coordinates: Vec<usize>,
    drops: &'a Cell<usize>,
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

#[test]
fn interleaved_releases_recycle_only_unpinned_openings() {
    let mut slab = Slab::new();
    let first = slab.insert(10, 2);
    let pinned = slab.insert(20, 1);
    let last = slab.insert(30, 1);
    assert_eq!(*slab.share(pinned), 20);
    assert!(slab.release(first, |_| ()).is_none());
    assert_eq!(slab.release(last, |v| *v), Some(30));
    assert!(slab.release(pinned, |_| ()).is_none());
    assert_eq!(slab.release(first, |v| *v), Some(10));

    let next = slab.next_slot();
    let a = slab.insert(40, 1);
    assert_eq!(a, next);
    let b = slab.insert(50, 1);
    assert_ne!(a, b);
    assert_eq!(slab.slots.len(), 3);
    assert_eq!(slab.release(pinned, |v| *v), Some(20));
    assert_eq!(slab.insert(60, 1), pinned);
    assert_eq!(slab.get(a), Some(&40));
    assert_eq!(slab.get(b), Some(&50));
}

#[test]
fn early_owner_survives_row_recycling_and_transfers_its_backing() {
    const ROWS: usize = 4096;
    let drops = Cell::new(0);
    let opening = |row| Opening {
        coordinates: vec![row, row + 1],
        drops: &drops,
    };
    let mut slab = Slab::new();
    let early = opening(0);
    let backing = early.coordinates.as_ptr();
    let winner = slab.insert(early, 1);
    slab.share(winner);
    assert!(slab.release(winner, |_| ()).is_none());

    for row in 1..ROWS {
        let current = slab.insert(opening(row), 2);
        assert!(slab.release(current, |_| ()).is_none());
        assert_eq!(drops.get(), row - 1);
        assert_eq!(slab.release(current, |o| o.coordinates[0]), Some(row));
        assert_eq!(drops.get(), row);
        assert_eq!(slab.slots.len(), 2);
        assert_eq!(slab.get(winner).unwrap().coordinates.as_ptr(), backing);
    }

    slab.share(winner);
    let selected = slab.take(winner);
    assert!(slab.get(winner).is_none());
    let other = slab.insert(opening(ROWS), 1);
    assert_ne!(other, winner);
    assert!(slab.release(winner, |_| ()).is_none());
    assert_eq!(slab.next_slot(), 2);
    assert_eq!(slab.get(other).unwrap().coordinates[0], ROWS);
    drop(slab);
    assert_eq!(drops.get(), ROWS);
    assert_eq!(selected.coordinates.as_ptr(), backing);
    assert_eq!(selected.coordinates, [0, 1]);
    drop(selected);
    assert_eq!(drops.get(), ROWS + 1);
}
