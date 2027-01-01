use solverforge_config::SelectionOrder;

use super::{
    GroupChangeCoordinates, GroupChangeCursor, GroupChangeEmitter, GroupSnapshot, GroupStores,
    GroupSwapCoordinates, GroupSwapCursor, GroupSwapEmitter, MoveStreamContext, Observe,
    OwnerRestriction, PlacementStream, SnapshotTable,
};
use crate::stats::choice::Cost;
use crate::test_utils::TestSolution;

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
    }
    assert!(!stream.advance(context));
}

#[derive(Debug)]
struct BorrowOnly;

impl<'a> GroupSwapEmitter<'a, TestSolution> for BorrowOnly {
    type Move = GroupSwapCoordinates<'a>;

    fn emit_group_swap(&self, coordinates: Self::Move) -> Self::Move {
        coordinates
    }
}

impl<'a> GroupChangeEmitter<'a, TestSolution> for BorrowOnly {
    type Move = GroupChangeCoordinates<'a>;

    fn emit_group_change(&self, coordinates: Self::Move) -> Self::Move {
        coordinates
    }
}

#[derive(Default)]
struct Work {
    cost: Cost,
    polls: usize,
    stop_at: usize,
}

impl Observe for Work {
    fn stopped(&mut self) -> bool {
        self.polls += 1;
        self.polls == self.stop_at
    }

    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.cost)
    }
}

fn group(owner: usize, positions: impl IntoIterator<Item = usize>) -> GroupSnapshot {
    GroupSnapshot {
        members: positions.into_iter().map(|pos| (owner, pos)).collect(),
        restriction: OwnerRestriction::Unrestricted,
    }
}

#[test]
fn random_swap_draws_borrow_both_spilled_snapshots_at_original_ranks() {
    let positions = [[4, 0, 3, 1, 2], [1, 3, 0, 2, 4], [2, 4, 1, 0, 3]];
    for (seed, expected) in [
        (2, &[(1, 2, 2), (0, 2, 33), (0, 2, 36)][..]),
        (5, &[(0, 1, 12), (0, 2, 15)][..]),
    ] {
        let mut mixed = group(0, positions[0]);
        mixed.members[4].0 = 1;
        let mut fixed = group(3, positions[0]);
        fixed.restriction = OwnerRestriction::Fixed(3);
        let groups = vec![
            group(0, positions[0]),
            group(0, []),
            group(1, positions[1]),
            mixed,
            group(2, positions[2]),
            fixed,
            group(4, [0]),
            group(5, []),
        ];
        let context =
            MoveStreamContext::new(0, seed, None).with_selection_order(SelectionOrder::Random);
        let mut work = Work::default();
        let mut cursor = GroupSwapCursor::new(BorrowOnly, groups, context, 3, &mut work).unwrap();
        assert_eq!(work.polls, 6);
        assert_eq!(work.cost.probes, 0);
        for slot in [1, 3, 7] {
            assert!(cursor.groups.table()[slot].is_none());
        }
        let pointers = [0, 2, 4].map(|slot| {
            let snapshot = cursor.groups.table()[slot].as_ref().unwrap();
            assert!(snapshot.positions.spilled());
            snapshot.positions.as_ptr()
        });
        let mut stores = GroupStores::default();
        let mut writers = stores.writer();
        for &(first, second, probes) in expected {
            let view = cursor.pull(&mut work, &mut writers).unwrap();
            assert_eq!((view.first_entity, view.second_entity), (first, second));
            assert_eq!(view.first_positions, positions[first]);
            assert_eq!(view.second_positions, positions[second]);
            assert_eq!(view.first_positions.as_ptr(), pointers[first]);
            assert_eq!(view.second_positions.as_ptr(), pointers[second]);
            assert_eq!(work.cost.probes, probes);
        }
        assert!(cursor.pull(&mut work, &mut writers).is_none());
        assert_eq!(work.cost.probes, 64);
    }
}

#[test]
fn swap_cancellation_stops_snapshot_chunks_and_preserves_unprobed_pair() {
    let context = MoveStreamContext::default();
    let mut work = Work {
        stop_at: 2,
        ..Work::default()
    };
    let groups = vec![group(0, 0..65)];
    assert!(GroupSwapCursor::new(BorrowOnly, groups, context, 0, &mut work).is_none());
    assert_eq!(work.polls, 2);
    assert_eq!(work.cost.probes, 0);

    let groups = vec![group(0, [3]), group(1, [1]), group(2, [0])];
    let mut cursor = GroupSwapCursor::new(BorrowOnly, groups, context, 0, &mut ()).unwrap();
    let mut work = Work {
        stop_at: 2,
        ..Work::default()
    };
    let mut stores = GroupStores::default();
    let mut writers = stores.writer();
    assert!(cursor.pull(&mut work, &mut writers).is_none());
    assert!(matches!(cursor.groups, SnapshotTable::Local(_)));
    assert_eq!(work.cost.probes, 1);
    let view = cursor.pull(&mut work, &mut writers).unwrap();
    assert_eq!((view.first_entity, view.second_entity), (0, 1));
    assert_eq!(work.cost.probes, 2);
    assert_eq!(cursor.remaining_count(), 2);
}

#[test]
fn group_changes_keep_inline_and_spilled_sources_after_cursor_drop() {
    let mut stores = GroupStores::default();
    let mut writers = stores.writer();
    let mut retained = Vec::new();
    for size in [2, 6] {
        let groups = vec![group(0, 0..size)];
        let source = groups[0].members.as_ptr();
        let mut cursor = GroupChangeCursor::new(
            BorrowOnly,
            groups,
            vec![size, 1],
            MoveStreamContext::default(),
            None,
            0,
        );
        for skipped in (0..=size).rev() {
            let draw = cursor.pull(&mut (), &mut writers).unwrap();
            assert_eq!(draw.destination_entity, 1);
            assert!(draw
                .destination_positions
                .iter()
                .copied()
                .eq((0..=size).filter(|&i| i != skipped)));
            assert_eq!(draw.sources.as_ptr(), source);
            retained.push(draw);
        }
        assert!(cursor.pull(&mut (), &mut writers).is_none());
    }
    for draw in retained {
        assert!(draw
            .sources
            .iter()
            .copied()
            .eq((0..draw.sources.len()).map(|i| (0, i))));
    }
}

#[test]
fn count_only_group_openings_keep_their_tables_local() {
    let context = MoveStreamContext::default();
    let mut changes = GroupChangeCursor::new(
        BorrowOnly,
        vec![group(0, 0..2)],
        vec![2, 1],
        context,
        None,
        0,
    );
    assert_eq!(changes.remaining_count(), 3);
    assert!(matches!(changes.groups, SnapshotTable::Local(_)));
    let mut swaps = GroupSwapCursor::new(
        BorrowOnly,
        vec![group(0, [0]), group(1, [1])],
        context,
        0,
        &mut (),
    )
    .unwrap();
    assert_eq!(swaps.remaining_count(), 1);
    assert!(matches!(swaps.groups, SnapshotTable::Local(_)));
}
