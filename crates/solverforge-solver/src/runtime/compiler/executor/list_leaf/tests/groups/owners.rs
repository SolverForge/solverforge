//! A grouped relocation with more owners than the inline owner cache.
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
    let mut cursor = fixture.selector.open_cursor(&fixture.providers, &d);
    let candidate = cursor.next_owned_candidate(d.working_solution()).unwrap();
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
