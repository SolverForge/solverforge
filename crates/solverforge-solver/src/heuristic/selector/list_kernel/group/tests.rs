use solverforge_config::SelectionOrder;

use super::{
    GroupChangeCoordinates, GroupChangeCursor, GroupChangeEmitter, GroupPools, GroupSnapshot,
    GroupStores, GroupSwapCoordinates, GroupSwapCursor, GroupSwapEmitter, GroupWriters,
    MoveStreamContext, Observe, OwnerRestriction, PlacementStream, SnapshotTable, SwapTable,
};
use crate::stats::choice::Cost;
use crate::test_utils::TestSolution;

#[test]
fn canonical_spilled_placements_use_only_the_gap_buffer() {
    let mut stream = PlacementStream::new(6, 1, None, 7);
    let context = MoveStreamContext::default();
    let source = group(0, 0..6);
    for skipped in (0..=6).rev() {
        let positions = stream
            .next(&source, 1, context, true, &mut ())
            .unwrap()
            .unwrap();
        assert!(stream.values.spilled());
        assert!(stream.offsets.is_empty());
        assert!(!stream.offsets.spilled());
        assert!(positions.into_iter().eq((0..=6).filter(|&i| i != skipped)));
    }
    assert!(stream
        .next(&source, 1, context, true, &mut ())
        .unwrap()
        .is_none());
}

#[path = "tests/change.rs"]
mod change;

#[derive(Debug)]
struct BorrowOnly;

impl<'a> GroupSwapEmitter<'a, TestSolution> for BorrowOnly {
    type Move = GroupSwapCoordinates<'a>;

    fn emit_group_swap(&self, coordinates: Self::Move, table: Option<&SwapTable>) -> Self::Move {
        assert!(table.is_none());
        coordinates
    }
}

impl<'a> GroupChangeEmitter<'a, TestSolution> for BorrowOnly {
    type Move = GroupChangeCoordinates<'a>;

    fn emit_group_change(
        &self,
        coordinates: Self::Move,
        table: Option<&Vec<GroupSnapshot>>,
    ) -> Self::Move {
        assert!(table.is_none());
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
            let (_, slots, _) = cursor.groups.table()[slot].as_ref().unwrap();
            assert!(slots.spilled());
            slots.as_ptr()
        });
        let mut stores = GroupStores::default();
        let mut writers = stores.writer();
        for &(first, second, probes) in expected {
            let pair = cursor.pull(&mut work, &mut writers).unwrap();
            let view = pair.view();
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
fn sole_swap_transfers_inline_and_spilled_slots_without_a_writer() {
    for (order, seed) in [
        (SelectionOrder::Original, 0),
        (SelectionOrder::Shuffled, 9),
        (SelectionOrder::Random, 11),
        (SelectionOrder::Random, 6),
    ] {
        let context = MoveStreamContext::new(0, seed, None).with_selection_order(order);
        for size in [2, 6] {
            let groups = vec![group(1, (0..size).rev()), group(0, 0..size)];
            let mut cursor = GroupSwapCursor::new(BorrowOnly, groups, context, 0, &mut ()).unwrap();
            let original = [0, 1].map(|i| cursor.groups.table()[i].as_ref().unwrap().1.as_ptr());
            let mut writers = GroupWriters::empty();
            let mut work = Work {
                stop_at: 1,
                ..Work::default()
            };
            assert!(cursor.pull(&mut work, &mut writers).is_none());
            assert_eq!(work.cost.probes, 0);
            let pair = cursor.pull(&mut work, &mut writers).unwrap();
            assert!(cursor.groups.table().is_empty());
            if work.cost.probes < 4 {
                work.stop_at = work.polls + 1;
                let probes = work.cost.probes;
                assert!(cursor.pull(&mut work, &mut writers).is_none());
                assert_eq!(work.cost.probes, probes);
            }
            assert!(cursor.pull(&mut work, &mut writers).is_none());
            assert_eq!(work.cost.probes, 4);
            drop(cursor);
            let view = pair.view();
            assert_eq!((view.first_entity, view.second_entity), (1, 0));
            assert_eq!(view.first_positions.as_ptr(), original[0]);
            assert_eq!(view.second_positions.as_ptr(), original[1]);
            assert!(view.first_positions.iter().copied().eq((0..size).rev()));
            assert!(view.second_positions.iter().copied().eq(0..size));
        }
    }
}

#[test]
fn two_slot_random_swaps_share_repeated_outer_and_partner_draws() {
    for (seed, ranks) in [(1, [1, 2]), (13, [1, 3])] {
        let context =
            MoveStreamContext::new(0, seed, None).with_selection_order(SelectionOrder::Random);
        let groups = vec![group(0, [0]), group(1, [1])];
        let mut cursor = GroupSwapCursor::new(BorrowOnly, groups, context, 0, &mut ()).unwrap();
        let mut stores = GroupStores::default();
        let mut writers = stores.writer();
        let mut work = Work::default();
        let draws = ranks.map(|rank| {
            let pair = cursor.pull(&mut work, &mut writers).unwrap();
            assert_eq!(work.cost.probes, rank);
            pair
        });
        assert!(cursor.pull(&mut work, &mut writers).is_none());
        assert_eq!(work.cost.probes, 4);
        drop(cursor);
        let [a, b] = draws.each_ref().map(|pair| pair.view());
        assert!(std::ptr::eq(a.first_positions, b.first_positions));
        assert!(std::ptr::eq(a.second_positions, b.second_positions));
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
    let pair = cursor.pull(&mut work, &mut writers).unwrap();
    let view = pair.view();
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
            assert_eq!(draw.view().sources.as_ptr(), source);
            retained.push(draw);
        }
        assert!(cursor.pull(&mut (), &mut writers).is_none());
    }
    for draw in retained {
        let draw = draw.view();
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

#[derive(Debug)]
struct Indexed;

impl<'a> GroupChangeEmitter<'a, TestSolution> for Indexed {
    type Move = GroupChangeCoordinates<'a>;

    fn emit_group_change(
        &self,
        coordinates: Self::Move,
        table: Option<&Vec<GroupSnapshot>>,
    ) -> Self::Move {
        let table = table.expect("indexed change");
        assert!(std::ptr::eq(
            coordinates.resolve(table).sources,
            table[0].members.as_slice()
        ));
        coordinates
    }
}

impl<'a> GroupSwapEmitter<'a, TestSolution> for Indexed {
    type Move = GroupSwapCoordinates<'a>;

    fn emit_group_swap(&self, coordinates: Self::Move, table: Option<&SwapTable>) -> Self::Move {
        let table = table.expect("indexed swap");
        assert!(std::ptr::eq(
            coordinates.resolve(table).first_positions,
            table[0].as_ref().unwrap().1.as_slice()
        ));
        coordinates
    }
}

#[test]
fn indexed_group_draws_keep_original_storage_until_last_release() {
    let context = MoveStreamContext::default();
    let groups = vec![group(0, 0..6)];
    let source = groups[0].members.as_ptr();
    let mut changes = GroupChangeCursor::new(Indexed, groups, vec![6, 1], context, None, 0);
    let mut swaps = GroupSwapCursor::new(
        Indexed,
        vec![group(0, [0]), group(1, [1]), group(2, [2])],
        context,
        0,
        &mut (),
    )
    .unwrap();
    let positions = [0, 1, 2].map(|i| swaps.groups.table()[i].as_ref().unwrap().1.as_ptr());
    let mut pools = GroupPools::default();
    let mut writers = GroupWriters::empty();
    let draws = [1, 2].map(|partner| {
        writers.exchange(&mut pools, Some(3));
        let change = changes.pull(&mut (), &mut writers).unwrap();
        let swap = swaps.pull(&mut (), &mut writers).unwrap();
        writers.exchange(&mut pools, None);
        let c = change.opening_id().unwrap();
        let s = swap.opening_id().unwrap();
        pools.changes.as_mut().unwrap().share(c);
        pools.swaps.as_mut().unwrap().share(s);
        (partner, change, swap, c, s)
    });
    drop((changes, swaps));
    let mut changes = pools.changes.unwrap();
    let mut swaps = pools.swaps.unwrap();
    assert_eq!((changes.high_water(), swaps.high_water()), (1, 1));
    changes.close(3);
    swaps.close(3);
    for (partner, change, swap, c, s) in draws {
        assert_eq!(
            change.resolve(changes.get(c).unwrap()).sources.as_ptr(),
            source
        );
        let view = swap.resolve(swaps.get(s).unwrap());
        assert_eq!(view.first_positions.as_ptr(), positions[0]);
        assert_eq!(view.second_positions.as_ptr(), positions[partner]);
        changes.release(c);
        swaps.release(s);
        assert_eq!(changes.get(c).is_none(), partner == 2);
        assert_eq!(swaps.get(s).is_none(), partner == 2);
    }
}
#[test]
fn earlier_group_winners_own_their_original_buffers_across_recycled_rows() {
    let mut pools = GroupPools::default();
    let mut writers = GroupWriters::empty();
    let mut retained = None;
    for _ in 0..128 {
        let groups = vec![group(0, 0..6)];
        let source = groups[0].members.as_ptr();
        let mut changes = GroupChangeCursor::new(
            Indexed,
            groups,
            vec![6, 1],
            MoveStreamContext::default(),
            None,
            0,
        );
        let mut swaps = GroupSwapCursor::new(
            Indexed,
            vec![group(0, [0]), group(1, [1]), group(2, [2])],
            MoveStreamContext::default(),
            0,
            &mut (),
        )
        .unwrap();
        let positions = [0, 1].map(|i| swaps.groups.table()[i].as_ref().unwrap().1.as_ptr());
        writers.exchange(&mut pools, Some(0));
        let change = changes.pull(&mut (), &mut writers).unwrap();
        let swap = swaps.pull(&mut (), &mut writers).unwrap();
        writers.exchange(&mut pools, None);
        let c =
            crate::heuristic::r#move::list_kernel::GroupId::Change(change.opening_id().unwrap());
        let s = crate::heuristic::r#move::list_kernel::GroupId::Swap(swap.opening_id().unwrap());
        pools.share(c);
        pools.share(s);
        pools.close(0);
        if retained.is_none() {
            retained = Some((change, swap, c, s, source, positions));
        } else {
            pools.release(c);
            pools.release(s);
        }
    }
    assert_eq!(pools.changes.as_ref().unwrap().high_water(), 2);
    assert_eq!(pools.swaps.as_ref().unwrap().high_water(), 2);
    let (change, swap, c, s, source, positions) = retained.unwrap();
    use crate::heuristic::r#move::list_kernel::GroupTable;
    let GroupTable::Change(table) = pools.take(c) else {
        unreachable!()
    };
    let change = change.into_owned(table);
    let GroupTable::Swap(table) = pools.take(s) else {
        unreachable!()
    };
    let swap = swap.into_owned(table);
    drop(pools);
    assert_eq!(change.view().sources.as_ptr(), source);
    assert_eq!(
        [
            swap.view().first_positions.as_ptr(),
            swap.view().second_positions.as_ptr()
        ],
        positions
    );
}
