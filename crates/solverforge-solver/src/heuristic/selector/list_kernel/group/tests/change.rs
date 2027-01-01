use super::super::{ordered_index, GROUP_SALT, MIX, PLACEMENT_SALT};
use super::{
    group, BorrowOnly, GroupChangeCursor, GroupStores, MoveStreamContext, SelectionOrder,
    SnapshotTable, Work,
};

// Independent depth-first enumeration of the first few draws. The seed of
// each level includes every preceding gap, not just the preceding position.
fn draws(
    context: MoveStreamContext,
    gaps: &mut Vec<usize>,
    remaining: usize,
    expected: &mut Vec<Vec<usize>>,
) {
    let level = gaps.len();
    if level == 130 {
        let mut base = 0;
        let positions: Vec<_> = gaps
            .iter()
            .map(|&gap| {
                let target = base + gap;
                base = target + 1;
                target
            })
            .collect();
        if !positions.iter().copied().eq(0..130) {
            expected.push(positions);
        }
        return;
    }
    let salt = (GROUP_SALT ^ PLACEMENT_SALT).wrapping_mul(MIX);
    let prefix = gaps.iter().fold(salt ^ level as u64, |hash, &gap| {
        (hash ^ gap as u64).wrapping_mul(MIX)
    });
    let range = if level == 0 {
        remaining
    } else {
        remaining.min(1)
    } + 1;
    for offset in 0..range {
        let gap = ordered_index(offset, range, context, prefix);
        gaps.push(gap);
        draws(context, gaps, remaining - gap, expected);
        gaps.pop();
        if expected.len() == 3 {
            break;
        }
    }
}

#[test]
fn group_change_resumes_member_scans_and_seeded_prefixes_without_redrawing() {
    for order in [
        SelectionOrder::Original,
        SelectionOrder::Shuffled,
        SelectionOrder::Random,
    ] {
        let context = MoveStreamContext::new(0, 17, None).with_selection_order(order);
        let mut expected = Vec::new();
        draws(context, &mut Vec::new(), 130, &mut expected);
        let mut cursor = GroupChangeCursor::new(
            BorrowOnly,
            vec![group(0, 0..130)],
            vec![260],
            context,
            Some(1),
            0,
        );
        let mut stores = GroupStores::default();
        let mut writers = stores.writer();
        let mut work = Work::default();
        let mut emitted = 0;
        let mut preparation_stops = 0;
        let mut position_stops = 0;
        while emitted < 3 {
            work.stop_at = work.polls + 2;
            if let Some(draw) = cursor.pull(&mut work, &mut writers) {
                assert_eq!(draw.destination_entity, 0);
                assert_eq!(draw.destination_positions.as_slice(), expected[emitted]);
                emitted += 1;
            } else {
                assert_eq!(work.polls, work.stop_at);
                assert!(work.polls < 5000, "interrupted placement made no progress");
                if work.cost.probes == 1 {
                    assert!(matches!(cursor.groups, SnapshotTable::Local(_)));
                    preparation_stops += 1;
                } else {
                    position_stops += 1;
                }
            }
        }
        assert!(preparation_stops >= if context.is_canonical() { 4 } else { 130 });
        assert!(position_stops >= 6);
        assert_eq!(work.cost.probes, if context.is_canonical() { 5 } else { 4 });
    }
}
