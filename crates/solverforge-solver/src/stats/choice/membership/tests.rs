use super::*;

#[test]
fn first_touch_is_unique_before_any_cursor_reads_the_transition() {
    let mut journal = Membership::default();
    let old = NonZeroU64::new(1);
    let new = NonZeroU64::new(2);
    journal.begin(old);
    for _ in 0..4096 {
        journal.touch(1, 7, true);
        journal.touch(0, 7, true);
    }
    assert_eq!(journal.touched.len(), 2);
    assert!(!journal.touched.spilled());
    assert!(journal.overflow.is_none());
    for _ in 0..2 {
        for row in (0..64).rev() {
            journal.touch(0, row, true);
        }
    }
    assert_eq!(
        journal.touched.len() + journal.overflow.as_ref().unwrap().len(),
        65
    );
    for _ in 0..2 {
        let rows = journal.rows(old, new).unwrap();
        assert!(rows
            .iter()
            .copied()
            .eq((0..64).map(|row| (0, row)).chain([(1, 7)])));
    }
    journal.begin(new);
    journal.touch(2, 0, true);
    assert_eq!(journal.rows(new, NonZeroU64::new(3)).unwrap(), &[(2, 0)]);
    journal.touch(2, 0, false);
    assert!(journal.rows(new, NonZeroU64::new(3)).is_none());
}
