// Tests for pillar grouping, the step the runtime pillar cursors build on.

use crate::heuristic::selector::pillar::SubPillarConfig;
use crate::heuristic::selector::pillar_support::{collect_pillar_groups, PillarGroups};

fn groups(values: &[Option<i32>], config: &SubPillarConfig) -> PillarGroups<'static, i32> {
    collect_pillar_groups(values.iter().copied().enumerate(), config)
}

#[test]
fn overlapping_windows_borrow_one_value_and_the_original_rows() {
    #[derive(Debug, Eq, PartialEq, Hash)]
    struct Value(usize);

    let config = SubPillarConfig {
        enabled: true,
        minimum_size: 2,
        maximum_size: 4,
    };
    let windows =
        collect_pillar_groups((0..7).rev().map(|row| (row, Some(Value(row % 2)))), &config);
    let expected: [&[usize]; 9] = [
        &[0, 2],
        &[2, 4],
        &[4, 6],
        &[0, 2, 4],
        &[2, 4, 6],
        &[0, 2, 4, 6],
        &[1, 3],
        &[3, 5],
        &[1, 3, 5],
    ];
    assert_eq!(windows.len(), expected.len());
    for (rank, rows) in expected.into_iter().enumerate() {
        let (value, window) = windows.get(rank);
        assert_eq!(window, rows);
        assert_eq!(value.0, rows[0] % 2);
        let (owner, whole) = windows.get(if value.0 == 0 { 5 } else { 8 });
        assert!(std::ptr::eq(value, owner));
        assert_eq!(window.as_ptr(), whole[rows[0] / 2..].as_ptr());
    }
}

#[test]
fn groups_entities_by_shared_value_and_drops_singletons() {
    let pillars = groups(
        &[Some(1), Some(1), Some(2), Some(2), Some(2), Some(3)],
        &SubPillarConfig::none(),
    );

    assert_eq!(pillars.len(), 2);
    assert_eq!(pillars.get(0).1, &[0, 1]);
    assert_eq!(pillars.get(1).1, &[2, 3, 4]);
}

#[test]
fn minimum_size_filters_small_groups() {
    let config = SubPillarConfig {
        minimum_size: 3,
        ..SubPillarConfig::none()
    };
    let pillars = groups(
        &[Some(1), Some(1), Some(2), Some(2), Some(2), Some(3)],
        &config,
    );

    assert_eq!(pillars.len(), 1);
    assert_eq!(pillars.get(0).1.len(), 3);
}

#[test]
fn groups_keep_canonical_first_entity_order() {
    let pillars = groups(
        &[Some(2), Some(2), Some(1), Some(1), Some(1)],
        &SubPillarConfig::none(),
    );

    assert_eq!(pillars.get(0).0, &2);
    assert_eq!(pillars.get(0).1, &[0, 1]);
    assert_eq!(pillars.get(1).0, &1);
    assert_eq!(pillars.get(1).1, &[2, 3, 4]);
}

#[test]
fn unassigned_entities_join_no_pillar() {
    let pillars = groups(&[Some(1), None, None, Some(1)], &SubPillarConfig::none());

    assert_eq!(pillars.len(), 1);
    assert_eq!(pillars.get(0).1, &[0, 3]);
}

#[test]
fn no_entities_yield_no_pillars() {
    assert_eq!(groups(&[], &SubPillarConfig::none()).len(), 0);
}
