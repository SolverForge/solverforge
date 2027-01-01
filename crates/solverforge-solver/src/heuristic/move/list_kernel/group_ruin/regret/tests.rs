use super::{distinct_routes, JointChoice, JointSearch};
use crate::list_groups::{search_eligible_placement, JointBounds, Placement};

#[test]
fn second_route_excludes_gaps_on_the_winning_route() {
    let mut calls = 0;
    let result = distinct_routes(&[2, 0, 1], |owners| {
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
    assert_eq!(distinct_routes(&[3, 1], probe), expected);
    assert_eq!(
        distinct_routes(&[3, 1], |owners| {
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
fn sampled_windows_borrow_sorted_owners_unless_the_subset_wraps() {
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
    let mut scratch = smallvec::SmallVec::new();
    let (all, limit) = super::owner_window(&plan, &owners[..5], &[20; 5], 3, &mut scratch);
    assert!(std::ptr::eq(all, &owners[..5]));
    assert_eq!(limit, Some(2));
    let (subset, limit) = super::owner_window(&plan, &owners, &[20; 8], 2, &mut scratch);
    assert!(std::ptr::eq(subset, &owners[2..]));
    assert_eq!(limit, Some(2));
    let (wrapped, limit) = super::owner_window(&plan, &owners, &[20; 8], 5, &mut scratch);
    assert_eq!(wrapped, &[1, 3, 5, 11, 13, 15]);
    assert_eq!(limit, Some(2));
}
