//! Borrowed group swap slots and inverse member order.

use smallvec::smallvec;

use crate::list_groups::JointPositions;
use crate::list_placement::OwnerRestriction;

use super::{GroupSwapCoordinates, Side};

const _: () = assert!(
    std::mem::size_of::<GroupSwapCoordinates<'static>>()
        <= std::mem::size_of::<super::GroupSwapView<'static>>()
);

#[test]
fn swap_view_borrows_both_groups_in_declared_order() {
    let first: JointPositions = smallvec![4, 0, 2, 6, 8];
    let second: JointPositions = smallvec![3, 5, 1, 7, 9];
    let table = vec![
        None,
        Some((1, first, OwnerRestriction::Unrestricted)),
        None,
        Some((0, second, OwnerRestriction::Unrestricted)),
    ];
    let first = &table[1].as_ref().unwrap().1;
    let second = &table[3].as_ref().unwrap().1;
    let coordinates = GroupSwapCoordinates::shared(&table, 1, 3);
    let view = coordinates.view();
    assert_eq!((view.first_entity, view.second_entity), (1, 0));
    assert!(std::ptr::eq(view.first_positions, first.as_slice()));
    assert!(std::ptr::eq(view.second_positions, second.as_slice()));
}

#[test]
fn legality_checks_physical_slots_without_reordering_members() {
    assert!(Side::new(1, &[0, 2, 4]).valid(5));
    assert!(Side::new(1, &[4, 0, 2]).valid(5));
    assert!(!Side::new(1, &[]).valid(5));
    assert!(!Side::new(1, &[2, 0, 2]).valid(5));
    assert!(!Side::new(1, &[0, 2, 2]).valid(5));
    assert!(!Side::new(1, &[5, 0, 2]).valid(5));
}

#[test]
fn increasing_positions_use_the_original_slice_without_a_permutation() {
    let positions = [0, 2, 4, 5, 6, 8];
    let side = Side::new(1, &positions);
    assert!(std::ptr::eq(side.positions, positions.as_slice()));
    assert!(side.order.is_empty());
}

#[derive(Debug, PartialEq)]
struct Member(usize);

#[test]
fn nonmonotone_sides_exchange_in_declared_order_and_restore_every_slot() {
    let left = Side::new(1, &[4, 0, 2]);
    let right = Side::new(0, &[3, 5, 1]);
    let mut lists = [
        (0..6).map(Member).collect::<Vec<_>>(),
        (6..12).map(Member).collect(),
    ];
    for undo in [false, true] {
        let mut remove = |owner: usize, position| lists[owner].remove(position);
        let a = left.take(undo, &mut remove);
        let b = right.take(undo, remove);
        let mut insert = |owner: usize, position, value| lists[owner].insert(position, value);
        left.place(undo, b, &mut insert);
        right.place(undo, a, insert);
        if !undo {
            assert_eq!(lists[0], [0, 10, 2, 6, 4, 8].map(Member));
            assert_eq!(lists[1], [3, 7, 5, 9, 1, 11].map(Member));
        }
    }
    assert_eq!(lists[0], [0, 1, 2, 3, 4, 5].map(Member));
    assert_eq!(lists[1], [6, 7, 8, 9, 10, 11].map(Member));
}
