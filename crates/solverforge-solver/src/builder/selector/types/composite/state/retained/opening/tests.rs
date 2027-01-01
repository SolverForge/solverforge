use super::OpeningPool;

#[test]
fn closing_without_a_draw_recycles_the_opening() {
    let mut pool = OpeningPool::new();
    let id = pool.open(10, 7);
    assert_eq!(pool.get(id), Some(&10));
    pool.close(7);
    assert_eq!(pool.get(id), None);
    assert_eq!(pool.open(20, 7), id);
    assert_eq!(pool.high_water(), 1);
}

#[test]
fn last_draw_releases_a_closed_opening() {
    let mut pool = OpeningPool::new();
    let id = pool.open(10, 7);
    pool.share(id);
    pool.close(7);
    let next = pool.open(20, 7);
    assert_ne!(next, id);
    assert_eq!(pool.get(id), Some(&10));
    pool.release(id);
    assert_eq!(pool.get(id), None);
    assert_eq!(pool.get(next), Some(&20));
    assert_eq!(pool.open(30, 2), id);
    assert_eq!(pool.high_water(), 2);
}

#[test]
fn interleaved_cursors_release_only_their_own_pins() {
    let mut pool = OpeningPool::new();
    pool.close(7);
    let first = pool.insert(10, Some(7));
    let other = pool.insert(20, Some(2));
    let second = pool.insert(30, Some(7));
    pool.release(other);
    pool.release(second);
    assert_eq!(pool.get(second), Some(&30));
    pool.close(7);
    pool.close(7);
    assert_eq!(pool.get(first), Some(&10));
    assert_eq!(pool.get(other), Some(&20));
    assert_eq!(pool.get(second), None);
    assert_eq!(pool.insert(40, None), second);
    pool.release(first);
    assert_eq!(pool.insert(50, None), first);
    pool.close(2);
    assert_eq!(pool.insert(60, None), other);
}

#[test]
fn sibling_winner_takes_the_original_backing_before_cursor_close() {
    struct Coordinates(Vec<usize>);
    let mut pool = OpeningPool::new();
    let source = Coordinates(vec![3, 5, 8]);
    let backing = source.0.as_ptr();
    let id = pool.insert(source, Some(1));
    pool.share(id);
    assert_eq!(pool.get(id).unwrap().0.as_ptr(), backing);
    let winner = pool.take(id);
    pool.close(1);
    let next = pool.insert(Coordinates(vec![13]), Some(1));
    assert_ne!(id, next);
    pool.release(id);
    assert_eq!(pool.get(next).unwrap().0, [13]);
    drop(pool);
    assert_eq!(winner.0.as_ptr(), backing);
    assert_eq!(winner.0, [3, 5, 8]);
}

#[test]
fn retained_early_draw_and_released_rows_use_only_two_slots() {
    let mut pool = OpeningPool::new();
    let early = pool.insert(0, Some(0));
    pool.close(0);
    for row in 1..=4096 {
        let id = pool.insert(row, Some(0));
        assert_eq!(id, 1);
        pool.close(0);
        assert_eq!(pool.get(id), Some(&row));
        pool.release(id);
        assert!(pool.get(id).is_none());
    }
    assert_eq!(pool.pins.len(), 1);
    assert_eq!(pool.take(early), 0);
}
