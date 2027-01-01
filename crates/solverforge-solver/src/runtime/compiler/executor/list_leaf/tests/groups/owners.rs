//! Storage identity of grouped moves and their owner lists.
use super::*;

fn all_members(plan: &ListPlan, _: &usize, members: &mut Vec<usize>) {
    members.extend(0..plan.elements.len());
}

#[test]
fn mixed_group_preserves_spilled_owner_order_through_trial_and_tabu() {
    let mut plan = initial_plan();
    plan.elements = (0..10).collect();
    plan.routes = (0..10).rev().map(|value| vec![value]).collect();
    let mut d = director(plan);
    let fixture = selector(
        ListLeafKind::GroupChange,
        group_change(Some(1)),
        grouped_slot(all_members),
    );
    let mut stores = GroupStores::default();
    let mut cursor = fixture.selector.open_cursor(&fixture.providers, &d);
    let candidate = cursor
        .pull_with_timing(
            d.working_solution(),
            &mut (),
            |_| None,
            &mut stores.writer(),
        )
        .unwrap();
    drop(cursor);
    let owners = candidate.entity_indices();
    assert!(owners.iter().copied().eq(0..10));
    assert!(candidate.is_doable(&d));
    let signature = candidate.tabu_signature(&d);
    assert!(signature
        .entity_tokens()
        .iter()
        .map(|token| token.entity_id)
        .eq(0..10));
    let undo = candidate.do_move(&mut d);
    assert!(d.working_solution().routes[0].iter().copied().eq(0..10));
    candidate.undo_move(&mut d, undo);
    assert!(d
        .working_solution()
        .routes
        .iter()
        .zip((0..10).rev())
        .all(|(route, value)| route == &[value]));
    assert!(std::ptr::eq(owners, candidate.entity_indices()));
    assert_eq!(signature, candidate.tabu_signature(&d));
}

#[test]
fn every_relocation_borrows_original_spilled_sources_after_cursor_drop() {
    use super::super::super::emission::RuntimeListEmitter;
    use crate::heuristic::r#move::list_kernel::MemberCoordinates;
    use crate::heuristic::selector::list_kernel::{GroupChangeCursor, GroupSnapshot};
    use crate::list_placement::OwnerRestriction;

    let (providers, slots) = Slot::collect(vec![grouped_slot(pairs)]);
    let members: MemberCoordinates = (0..6).map(|pos| (0, pos)).collect();
    assert!(members.spilled());
    let original = members.as_ptr();
    let mut stores = GroupStores::default();
    let mut writers = stores.writer();
    let mut cursor = GroupChangeCursor::<ListPlan, _>::new(
        RuntimeListEmitter::new(slots[0].bind(&providers), false),
        vec![GroupSnapshot {
            members,
            restriction: OwnerRestriction::Unrestricted,
        }],
        vec![6, 2],
        MoveStreamContext::default(),
        Some(0),
        0,
    );
    let retained = cursor.pull(&mut (), &mut writers).unwrap();
    let middle = cursor.pull(&mut (), &mut writers).unwrap();
    let last = cursor.pull(&mut (), &mut writers).unwrap();
    assert!(cursor.pull(&mut (), &mut writers).is_none());
    drop(cursor);
    for (offset, candidate) in [retained, middle, last].iter().enumerate() {
        let RuntimeListRecipe::GroupChange { coordinates, .. } = candidate.recipe() else {
            panic!("expected a group relocation");
        };
        let coordinates = coordinates.view();
        assert_eq!(coordinates.sources.as_ptr(), original);
        assert!(coordinates
            .sources
            .iter()
            .copied()
            .eq((0..6).map(|i| (0, i))));
        assert!(coordinates
            .destination_positions
            .iter()
            .copied()
            .eq(offset..offset + 6));
    }
}

#[test]
fn sole_swap_replays_after_later_openings_without_step_storage() {
    use crate::heuristic::selector::list_kernel::GroupWriters;

    fn halves(_: &ListPlan, value: &usize, members: &mut Vec<usize>) {
        let first = value / 4 * 4;
        members.extend(first..first + 4);
    }

    let fixture = selector(
        ListLeafKind::GroupSwap,
        MoveSelectorConfig::ListGroupSwapMoveSelector(Default::default()),
        grouped_slot(halves),
    );
    let mut d = director(initial_plan());
    let mut winner = None;
    for _ in 0..12 {
        let mut cursor = fixture.selector.open_cursor(&fixture.providers, &d);
        let candidate = cursor
            .pull_with_timing(
                d.working_solution(),
                &mut (),
                |_| None,
                &mut GroupWriters::empty(),
            )
            .unwrap();
        drop(cursor);
        assert!(candidate.is_doable(&d));
        let undo = candidate.do_move(&mut d);
        assert_eq!(
            d.working_solution().routes,
            [vec![4, 5, 6, 7], vec![0, 1, 2, 3]]
        );
        candidate.undo_move(&mut d, undo);
        assert_eq!(d.working_solution().routes, initial_plan().routes);
        winner.get_or_insert(candidate);
    }
    let winner = winner.unwrap();
    let undo = winner.do_move(&mut d);
    assert_eq!(
        d.working_solution().routes,
        [vec![4, 5, 6, 7], vec![0, 1, 2, 3]]
    );
    winner.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial_plan().routes);
}

#[test]
fn exchanges_share_both_groups_positions_after_cursor_drop() {
    let fixture = selector(
        ListLeafKind::GroupSwap,
        MoveSelectorConfig::ListGroupSwapMoveSelector(Default::default()),
        grouped_slot(pairs),
    );
    let d = director(initial_plan());
    let mut stores = GroupStores::default();
    let mut writers = stores.writer();
    let mut cursor = fixture.selector.open_cursor(&fixture.providers, &d);
    let swaps: Vec<_> = std::iter::from_fn(|| {
        cursor.pull_with_timing(d.working_solution(), &mut (), |_| None, &mut writers)
    })
    .collect();
    drop(cursor);
    let mut positions = [None; 4];
    let mut visits = [0; 4];
    for swap in &swaps {
        let RuntimeListRecipe::GroupSwap { coordinates, .. } = swap.recipe() else {
            panic!("expected a group swap");
        };
        let coordinates = coordinates.view();
        for (entity, slots) in [
            (coordinates.first_entity, coordinates.first_positions),
            (coordinates.second_entity, coordinates.second_positions),
        ] {
            let group = d.working_solution().routes[entity][slots[0]] / 2;
            let original = *positions[group].get_or_insert(slots);
            assert!(std::ptr::eq(original, slots));
            visits[group] += 1;
        }
    }
    assert_eq!(visits, [2; 4]);
}
