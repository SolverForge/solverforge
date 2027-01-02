use super::{probe_window, JointChoice, JointSearch};

use super::super::{group_ruin_trial, group_ruin_undo_move};
use crate::heuristic::r#move::list_kernel::StaticListRuinAccess;
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

#[derive(Clone, Debug)]
struct Routes {
    lists: [Vec<usize>; 3],
    destination: usize,
    score: Option<SoftScore>,
}

impl PlanningSolution for Routes {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

#[test]
fn first_group_changes_the_next_units_allowed_destination() {
    let access = StaticListRuinAccess {
        entity_count: |s: &Routes| s.lists.len(),
        list_len: |s, i| s.lists[i].len(),
        list_get: |s, i, p| s.lists[i].get(p).copied(),
        list_remove: |s, i, p| s.lists[i].remove(p),
        list_insert: |s, i, p, v| s.lists[i].insert(p, v),
        element_owner_fn: Some(|s, &v| {
            (v == 4 && s.lists[1].contains(&1)).then_some(s.destination)
        }),
        precedence_element_count: None,
        precedence_index_to_element: None,
        precedence_successors_fn: None,
        variable_name: "lists",
        descriptor_index: 0,
        list_field: None,
    };
    for second in [vec![4], vec![3, 4]] {
        let source: Vec<_> = [1, 2].into_iter().chain(second.iter().copied()).collect();
        let mut plan = singleton_plan();
        plan.removed.truncate(source.len());
        plan.unit_ends = smallvec::smallvec![2, source.len() as u16];
        for destination in [2, 0] {
            let mut d = ScoreDirector::simple(
                Routes {
                    lists: [source.clone(), vec![5], vec![6]],
                    destination,
                    score: None,
                },
                SolutionDescriptor::new("Routes", TypeId::of::<Routes>()),
                |_, _| 3,
            );
            let steps = group_ruin_trial(&access, &plan, &[0], &mut d, &mut ());
            if destination == 0 {
                // The eliminated source cannot be reopened by a new binding.
                assert!(steps.is_empty());
            } else {
                assert_eq!(steps.len(), source.len());
                assert_eq!(d.working_solution().lists[1], [1, 2, 5]);
                assert_eq!(
                    &d.working_solution().lists[2][..second.len()],
                    second.as_slice()
                );
                group_ruin_undo_move(&access, &plan, &steps, &mut d);
            }
            let lists = &d.working_solution().lists;
            assert_eq!(lists[0], source);
            assert_eq!(lists[1], [5]);
            assert_eq!(lists[2], [6]);
        }
    }
}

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

fn singleton_plan() -> super::GroupRuinPlan {
    super::GroupRuinPlan {
        removed: (0..8).map(|p| (0, p)).collect(),
        unit_ends: (1..=8).collect(),
        bounds: JointBounds::default(),
        regional: false,
        eliminate: true,
        widen: false,
        chain: false,
        skip_empty_destinations: false,
    }
}

#[test]
fn sampled_windows_borrow_sorted_owners_even_when_the_subset_wraps() {
    let plan = singleton_plan();
    let owners = [1, 3, 5, 7, 9, 11, 13, 15];
    let window = super::owner_window(&plan, &owners[..5], 3, |_| Some(20)).unwrap();
    let all = window.targets;
    assert!(std::ptr::eq(all[0], &owners[..5]));
    assert_eq!(window.sample, Some(2));
    let window = super::owner_window(&plan, &owners, 2, |_| Some(20)).unwrap();
    let subset = window.targets;
    assert!(std::ptr::eq(subset[0], &owners[2..]));
    assert_eq!(window.sample, Some(2));
    let window = super::owner_window(&plan, &owners, 5, |_| Some(20)).unwrap();
    let wrapped = window.targets;
    assert!(all[1].is_empty() && subset[1].is_empty());
    assert!(std::ptr::eq(wrapped[0], &owners[..3]));
    assert!(std::ptr::eq(wrapped[1], &owners[5..]));
    assert_eq!(window.sample, Some(2));
}

#[test]
fn large_windows_read_only_rotated_targets_and_keep_low_id_ties() {
    let mut plan = singleton_plan();
    let owners: Vec<_> = (0..4096).map(|i| 2 * i + 1).collect();
    plan.removed[0].0 = owners[4092] - 1;
    let mut reads = Vec::new();
    let window = super::owner_window(&plan, &owners, 2, |owner| {
        reads.push(owner);
        Some(owner + 1)
    })
    .unwrap();
    assert_eq!(reads, [1, 3, 5, 7, 8189, 8191]);
    assert_eq!(window.sample, Some(2));
    let mut parent = RepairBudget::new(&|| false, None);
    let mut allowance = Allowance::new(&mut parent);
    let result = probe_window(window.targets, false, |batch| {
        search_eligible_placement(
            batch,
            1,
            |owner| window.length(owner),
            plan.bounds,
            window.sample,
            |owner, positions, _| {
                assert!(allowance.edit() && allowance.score());
                assert!(positions[0] == 0 || positions[0] == owner + 1);
                Placement::Scored(1)
            },
        )
    });
    assert_eq!((parent.record.edits, parent.record.scores), (12, 12));
    assert_eq!(
        result,
        JointSearch::Done {
            best: Some(JointChoice {
                entity: 1,
                positions: smallvec::smallvec![0],
                score: 1,
            }),
            second: Some(1),
        }
    );
    let mut polls = 0;
    assert!(super::owner_window(&plan, &owners, 2, |_| {
        polls += 1;
        (polls != 3).then_some(1)
    })
    .is_none());
    assert_eq!(polls, 3);
}

#[test]
fn grouped_window_keeps_first_denied_edit_after_excluded_placements() {
    let mut plan = singleton_plan();
    plan.unit_ends.remove(0);
    let owners: Vec<_> = (0..4096).collect();
    let mut reads = 0;
    let window = super::owner_window(&plan, &owners, 0, |_| {
        reads += 1;
        Some(0)
    })
    .unwrap();
    assert_eq!(reads, 641);
    assert_eq!(window.targets[0], owners.as_slice());
    let mut parent = RepairBudget::new(&|| false, None);
    let mut allowance = Allowance::new(&mut parent);
    let result = probe_window(window.targets, false, |batch| {
        search_eligible_placement(
            batch,
            2,
            |owner| window.length(owner),
            plan.bounds,
            window.sample,
            |_, _, _| {
                if allowance.edit() {
                    Placement::<usize>::Excluded
                } else {
                    Placement::Stop
                }
            },
        )
    });
    assert_eq!(result, JointSearch::Interrupted);
    assert!(!allowance.poll());
    assert_eq!((parent.record.edits, parent.record.scores), (640, 0));
    assert!(parent.poll());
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
