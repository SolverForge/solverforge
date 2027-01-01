use super::{probe_window, JointChoice, JointSearch};
use crate::list_groups::{search_eligible_placement, JointBounds, Placement};

#[test]
fn second_route_excludes_gaps_on_the_winning_route() {
    let mut calls = 0;
    let result = probe_window([&[2], &[0, 1]], true, |owners| {
        search_eligible_placement(
            owners,
            1,
            |_| 1,
            JointBounds::default(),
            None,
            |entity, positions, _| {
                calls += 1;
                Placement::Scored([[98, 99], [7, 5], [2, 3]][entity][positions[0]])
            },
        )
    });
    assert_eq!(calls, 6);
    assert_eq!(
        result,
        JointSearch::Done {
            best: Some(JointChoice {
                entity: 0,
                positions: smallvec::smallvec![1],
                score: 99
            }),
            second: Some(7),
        }
    );
}

#[test]
fn tied_routes_keep_order_and_interruption_discards_partial_regret() {
    let probe = |owners: &[usize]| JointSearch::Done {
        best: Some(JointChoice {
            entity: owners[0],
            positions: smallvec::smallvec![0],
            score: 8,
        }),
        second: Some(5),
    };
    let mut expected = probe(&[3]);
    if let JointSearch::Done { second, .. } = &mut expected {
        *second = Some(8);
    }
    assert_eq!(probe_window([&[3], &[1]], true, probe), expected);
    assert_eq!(
        probe_window([&[3], &[1]], true, |owners| {
            if owners[0] == 1 {
                JointSearch::Interrupted
            } else {
                probe(owners)
            }
        }),
        JointSearch::Interrupted
    );
}

use super::{Allowance, Control, MAX_SCORES};
use crate::heuristic::r#move::list_kernel::RepairBudget;

#[test]
fn repair_allowances_stop_locally_and_charge_only_granted_work() {
    let mut parent = RepairBudget::new(&|| false, None);
    {
        let mut repair = Allowance::new(&mut parent);
        for _ in 0..640 {
            assert!(repair.edit());
        }
        assert!(!repair.edit());
        assert!(!repair.score());
        assert!(!repair.poll());
    }
    assert_eq!((parent.record.edits, parent.record.scores), (640, 0));
    assert!(parent.poll());
    {
        let mut repair = Allowance::new(&mut parent);
        for _ in 0..MAX_SCORES {
            assert!(repair.score());
        }
        assert!(!repair.score());
        assert!(!repair.edit());
    }
    assert_eq!((parent.record.edits, parent.record.scores), (640, 512));
    assert!(parent.poll());
}

#[test]
fn sampled_windows_borrow_sorted_owners_even_when_the_subset_wraps() {
    let plan = super::GroupRuinPlan {
        removed: (0..8).map(|p| (0, p)).collect(),
        unit_ends: (1..=8).collect(),
        bounds: JointBounds::default(),
        regional: false,
        eliminate: true,
        widen: false,
        chain: false,
        skip_empty_destinations: false,
    };
    let owners = [1, 3, 5, 7, 9, 11, 13, 15];
    let (all, limit) = super::owner_window(&plan, &owners[..5], &[20; 5], 3);
    assert!(std::ptr::eq(all[0], &owners[..5]));
    assert_eq!(limit, Some(2));
    let (subset, limit) = super::owner_window(&plan, &owners, &[20; 8], 2);
    assert!(std::ptr::eq(subset[0], &owners[2..]));
    assert_eq!(limit, Some(2));
    let (wrapped, limit) = super::owner_window(&plan, &owners, &[20; 8], 5);
    assert!(all[1].is_empty() && subset[1].is_empty());
    assert!(std::ptr::eq(wrapped[0], &owners[..3]));
    assert!(std::ptr::eq(wrapped[1], &owners[5..]));
    assert_eq!(limit, Some(2));
}

#[test]
fn wrapped_probes_keep_gap_or_route_regret_and_stop_at_the_same_charge() {
    let owners = [1, 3, 5, 7, 9];
    let targets = [&owners[..2], &owners[3..]];
    for regional in [false, true] {
        for winner in [1, 7] {
            for stop in [0, 3, 4, 7, 8] {
                let mut visits = Vec::new();
                let mut budget = RepairBudget::new(&|| false, Some(stop as u64));
                let result = probe_window(targets, regional, |batch| {
                    assert!(std::ptr::eq(&batch[0], &owners[(batch[0] - 1) / 2]));
                    search_eligible_placement(
                        batch,
                        1,
                        |_| 10,
                        JointBounds::default(),
                        Some(2),
                        |owner, positions, ranking| {
                            assert!(!ranking);
                            if !budget.edit() || !budget.score() {
                                return Placement::Stop;
                            }
                            visits.push((owner, positions[0]));
                            Placement::Scored(if owner == winner {
                                100 - positions[0]
                            } else {
                                owner
                            })
                        },
                    )
                });
                let order = [
                    (1, 0),
                    (1, 10),
                    (3, 0),
                    (3, 10),
                    (7, 0),
                    (7, 10),
                    (9, 0),
                    (9, 10),
                ];
                assert_eq!(budget.interrupted, stop < order.len());
                assert_eq!(visits, &order[..stop]);
                assert_eq!(budget.record.edits as usize, (stop + 1).min(order.len()));
                assert_eq!(budget.record.scores as usize, stop);
                if stop < order.len() {
                    assert_eq!(result, JointSearch::Interrupted);
                } else {
                    assert_eq!(
                        result,
                        JointSearch::Done {
                            best: Some(JointChoice {
                                entity: winner,
                                positions: smallvec::smallvec![0],
                                score: 100,
                            }),
                            second: Some(if regional { 9 } else { 90 }),
                        }
                    );
                }
            }
        }
    }
}
