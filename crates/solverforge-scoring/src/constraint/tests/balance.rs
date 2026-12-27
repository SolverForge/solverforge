// Tests for BalanceConstraint.

use crate::api::constraint_set::IncrementalConstraint;
use crate::constraint::balance::BalanceConstraint;
use crate::stream::collection_extract::{source, ChangeSource};
use crate::stream::filter::TrueFilter;
use solverforge_core::score::{Score, SoftScore};
use solverforge_core::{ConstraintRef, ImpactType};

#[derive(Clone)]
struct Shift {
    employee_id: Option<usize>,
}

#[derive(Clone)]
struct Solution {
    shifts: Vec<Shift>,
}

#[test]
fn test_balance_evaluate_equal_distribution() {
    let constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000), // 1000 per unit std_dev
        false,
    );

    // Equal distribution: 2 shifts each
    let solution = Solution {
        shifts: vec![
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(1),
            },
            Shift {
                employee_id: Some(1),
            },
        ],
    };

    // Mean = 2, all counts = 2, variance = 0, std_dev = 0
    assert_eq!(constraint.evaluate(&solution), SoftScore::of(0));
}

#[test]
fn test_balance_evaluate_unequal_distribution() {
    let constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000), // 1000 per unit std_dev
        false,
    );

    // Unequal: employee 0 has 3, employee 1 has 1
    let solution = Solution {
        shifts: vec![
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(1),
            },
        ],
    };

    // Mean = 2, variance = ((3-2)² + (1-2)²) / 2 = 1, std_dev = 1.0
    // base_score * std_dev = 1000 * 1.0 = 1000, negated = -1000
    assert_eq!(constraint.evaluate(&solution), SoftScore::of(-1000));
}

#[test]
fn test_balance_filters_unassigned() {
    let constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000),
        false,
    );

    // Employee 0: 2, Employee 1: 2, plus unassigned (ignored)
    let solution = Solution {
        shifts: vec![
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(1),
            },
            Shift {
                employee_id: Some(1),
            },
            Shift { employee_id: None },
        ],
    };

    // Balanced, std_dev = 0
    assert_eq!(constraint.evaluate(&solution), SoftScore::of(0));
}

#[test]
fn test_balance_incremental() {
    let mut constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000),
        false,
    );

    let solution = Solution {
        shifts: vec![
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(1),
            },
            Shift {
                employee_id: Some(1),
            },
        ],
    };

    // Initialize with balanced state (std_dev = 0)
    let initial = constraint.initialize(&solution);
    assert_eq!(initial, SoftScore::of(0));

    // Retract one shift from employee 0
    let delta = constraint.on_retract(&solution, 0, 0);
    /* Now: employee 0 has 1, employee 1 has 2
    Mean = 1.5, variance = (0.25 + 0.25) / 2 = 0.25, std_dev = 0.5
    Score = -1000 * 0.5 = -500
    */
    assert_eq!(delta, SoftScore::of(-500));

    // Insert it back
    let delta = constraint.on_insert(&solution, 0, 0);
    // Back to balanced: delta = +500
    assert_eq!(delta, SoftScore::of(500));
}

#[test]
fn test_balance_unrelated_descriptor_is_noop() {
    let mut constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000),
        false,
    );

    let solution = Solution {
        shifts: vec![
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(1),
            },
        ],
    };

    constraint.initialize(&solution);
    assert_eq!(constraint.on_insert(&solution, 0, 1), SoftScore::zero());
}

#[test]
fn test_balance_empty_solution() {
    let constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000),
        false,
    );

    let solution = Solution { shifts: vec![] };
    assert_eq!(constraint.evaluate(&solution), SoftScore::of(0));
}

#[test]
fn test_balance_single_employee() {
    let constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000),
        false,
    );

    // Single employee with 5 shifts - no variance possible
    let solution = Solution {
        shifts: vec![
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
        ],
    };

    // With only one group, variance = 0
    assert_eq!(constraint.evaluate(&solution), SoftScore::of(0));
}

#[test]
fn test_balance_reward() {
    let constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance reward"),
        ImpactType::Reward,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(1000),
        false,
    );

    let solution = Solution {
        shifts: vec![
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(0),
            },
            Shift {
                employee_id: Some(1),
            },
        ],
    };

    // std_dev = 1.0, reward = +1000
    assert_eq!(constraint.evaluate(&solution), SoftScore::of(1000));
}

#[test]
fn balance_penalty_is_unchanged_by_an_extra_shift_per_employee() {
    let mut constraint = BalanceConstraint::new(
        ConstraintRef::new("", "Balance"),
        ImpactType::Penalty,
        source(
            (|s: &Solution| s.shifts.as_slice()) as fn(&Solution) -> &[Shift],
            ChangeSource::Descriptor(0),
        ),
        TrueFilter,
        |shift: &Shift| shift.employee_id,
        SoftScore::of(5),
        false,
    );

    // One of ten employees has three extra shifts. The population deviation
    // is 0.9 in both cases, so the penalty rounds from -4.5 to -5.
    for shifts_per_employee in [1, 2] {
        let solution = Solution {
            shifts: (0..10)
                .cycle()
                .take(10 * shifts_per_employee)
                .chain([0; 3])
                .map(|id| Shift {
                    employee_id: Some(id),
                })
                .collect(),
        };
        assert_eq!(constraint.evaluate(&solution), SoftScore::of(-5));
        assert_eq!(constraint.initialize(&solution), SoftScore::of(-5));

        let last = solution.shifts.len() - 1;
        assert_eq!(constraint.on_retract(&solution, last, 0), SoftScore::of(2));
        assert_eq!(constraint.on_insert(&solution, last, 0), SoftScore::of(-2));
    }
}
