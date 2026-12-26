use super::super::ConstructionGroupSlotKey;
use super::*;

#[test]
fn group_frontier_keeps_only_the_current_revision() {
    let mut frontier = ConstructionFrontier::new();
    let explicit =
        |group, row| ConstructionGroupSlotId::new(group, ConstructionGroupSlotKey::Explicit(row));
    let targets = || {
        ConstructionGroupSlotId::new(
            0,
            ConstructionGroupSlotKey::Targets(vec![ConstructionSlotId::new(0, 0)]),
        )
    };
    frontier.mark_group_completed(explicit(0, 0), 1);
    assert!(!frontier.is_group_completed(&explicit(1, 0), 1));
    assert!(!frontier.is_group_completed(&targets(), 1));
    frontier.mark_group_completed(targets(), 1);
    frontier.mark_group_completed(explicit(1, 0), 1);
    assert!(frontier.is_group_completed(&explicit(0, 0), 1));
    assert!(frontier.is_group_completed(&targets(), 1));
    assert!(frontier.is_group_completed(&explicit(1, 0), 1));
    assert!(!frontier.is_group_completed(&targets(), 2));
    for revision in 2..=512 {
        frontier.mark_group_completed(explicit(0, revision as usize), revision);
    }
    assert_eq!(frontier.completed_groups.len(), 1);
    frontier.reset();
    assert!(!frontier.is_group_completed(&explicit(0, 512), 512));
}
