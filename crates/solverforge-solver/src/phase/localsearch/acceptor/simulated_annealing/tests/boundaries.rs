use super::*;
use solverforge_core::score::BendableScore;

type Levels = BendableScore<2, 2>;

#[derive(Clone, Debug)]
struct MultiLevelSol(Option<Levels>);

impl PlanningSolution for MultiLevelSol {
    type Score = Levels;

    fn score(&self) -> Option<Levels> {
        self.0
    }

    fn set_score(&mut self, score: Option<Levels>) {
        self.0 = score;
    }
}

#[test]
fn second_hard_veto_leaves_no_samples_or_draws_for_either_soft_level() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        0.5,
        DEFAULT_HILL_CLIMBING_TEMPERATURE,
        HardRegressionPolicy::NeverAcceptHardRegression,
        SimulatedAnnealingCalibration {
            sample_size: 2,
            target_acceptance_probability: 0.5,
            fallback_temperature: 1.0,
        },
        42,
    );
    let start = Levels::of([0, i64::MAX], [i64::MIN, i64::MAX]);
    let veto = Levels::of([0, i64::MAX - 1], [i64::MAX, i64::MIN]);
    Acceptor::<MultiLevelSol>::enable_adaptive_history(&mut a);
    Acceptor::<MultiLevelSol>::phase_started(&mut a, &start);
    for progress in [false, true, false] {
        assert!(!Acceptor::<MultiLevelSol>::is_accepted(
            &mut a, &start, &veto, None
        ));
        assert!(Acceptor::<MultiLevelSol>::is_accepted(
            &mut a, &veto, &start, None
        ));
        Acceptor::<MultiLevelSol>::step_ended(&mut a, &start, None);
        Acceptor::<MultiLevelSol>::search_window(&mut a, progress);
        assert_eq!(a.starting_temperatures, [0.0; 4]);
        assert!(a.current_temperatures().iter().all(|t| t.is_finite()));
    }
    let soft = Levels::of([0, i64::MAX], [i64::MIN, i64::MAX - 1]);
    assert!(!Acceptor::<MultiLevelSol>::is_accepted(
        &mut a, &start, &soft, None
    ));
    let mut draws = SmallRng::seed_from_u64(42);
    assert_eq!(
        Acceptor::<MultiLevelSol>::is_accepted(&mut a, &start, &soft, None),
        draws.random::<f64>() < 0.5
    );
    assert_eq!(a.rng.random::<u64>(), draws.random::<u64>());
    assert_eq!(
        a.starting_temperatures,
        [0.0, 0.0, 0.0, 1.0 / std::f64::consts::LN_2]
    );
    assert!(a
        .calibration_state
        .unwrap()
        .samples_by_level
        .iter()
        .all(Vec::is_empty));
}

#[test]
fn static_restart_discards_partial_and_completed_full_range_samples() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        0.5,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 2,
            target_acceptance_probability: 0.5,
            fallback_temperature: 3.0,
        },
        42,
    );
    let start = Levels::of([0, i64::MAX], [i64::MIN, 0]);
    let hard = Levels::of([0, i64::MIN], [i64::MAX, 0]);
    let soft = Levels::of([0, i64::MAX], [i64::MIN, -7]);
    let mut draws = SmallRng::seed_from_u64(42);
    Acceptor::<MultiLevelSol>::phase_started(&mut a, &start);
    assert!(!Acceptor::<MultiLevelSol>::is_accepted(
        &mut a, &start, &soft, None
    ));
    let full = u64::MAX as f64 / std::f64::consts::LN_2;
    let small = 7.0 / std::f64::consts::LN_2;
    for (candidate, expected) in [
        (hard, [3.0, full, 3.0, 3.0]),
        (soft, [3.0, 3.0, 3.0, small]),
    ] {
        Acceptor::<MultiLevelSol>::phase_started(&mut a, &start);
        assert!(!Acceptor::<MultiLevelSol>::is_accepted(
            &mut a, &start, &candidate, None
        ));
        assert_eq!(a.current_temperatures(), &[0.0; 4]);
        assert_eq!(
            Acceptor::<MultiLevelSol>::is_accepted(&mut a, &start, &candidate, None),
            draws.random::<f64>() < 0.5
        );
        assert_eq!(a.current_temperatures(), &expected);
        Acceptor::<MultiLevelSol>::step_ended(&mut a, &start, None);
    }
    assert_eq!(a.rng.random::<u64>(), draws.random::<u64>());
}

#[test]
fn calibration_and_reheating_change_decisions_on_the_same_draws() {
    let start = SoftScore::of(0);
    let trace = |adaptive: bool, reheat: bool| {
        let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
            0.125,
            0.0,
            HardRegressionPolicy::TemperatureControlled,
            SimulatedAnnealingCalibration {
                sample_size: 3,
                target_acceptance_probability: 0.5,
                fallback_temperature: 0.0,
            },
            42,
        );
        if adaptive {
            Acceptor::<SimpleSol>::enable_adaptive_history(&mut a);
        }
        Acceptor::<SimpleSol>::phase_started(&mut a, &start);
        let mut draws = SmallRng::seed_from_u64(42);
        for loss in [2, 98] {
            assert!(!Acceptor::<SimpleSol>::is_accepted(
                &mut a,
                &start,
                &SoftScore::of(-loss),
                None,
            ));
        }
        // The third sample starts acceptance: static mean 34 versus median 2.
        let ceiling = if adaptive { 2.0 } else { 34.0 } / std::f64::consts::LN_2;
        let candidate = SoftScore::of(-2);
        assert_eq!(
            Acceptor::<SimpleSol>::is_accepted(&mut a, &start, &candidate, None),
            draws.random::<f64>() < (-2.0 / ceiling).exp()
        );
        assert_eq!(a.current_temperatures(), &[ceiling]);
        Acceptor::<SimpleSol>::step_ended(&mut a, &start, None);
        if reheat {
            Acceptor::<SimpleSol>::search_window(&mut a, false);
        }
        let expected = ceiling * if reheat { 0.25 } else { 0.125 };
        let decisions: [bool; 256] = std::array::from_fn(|_| {
            let accepted = Acceptor::<SimpleSol>::is_accepted(&mut a, &start, &candidate, None);
            assert_eq!(a.current_temperatures(), &[expected]);
            assert_eq!(accepted, draws.random::<f64>() < (-2.0 / expected).exp());
            accepted
        });
        assert_eq!(a.rng.random::<u64>(), draws.random::<u64>());
        decisions
    };
    let original = trace(false, false);
    let calibrated = trace(true, false);
    let reheated = trace(true, true);
    assert_ne!(original, calibrated);
    assert_ne!(calibrated, reheated);
}

#[test]
fn median_refresh_preserves_cooling_only_until_restart() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        0.5,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 3,
            target_acceptance_probability: 0.5,
            fallback_temperature: 0.0,
        },
        42,
    );
    let start = SoftScore::of(0);
    let sample = |a: &mut SimulatedAnnealingAcceptor<'_>, loss: i64| {
        Acceptor::<SimpleSol>::is_accepted(a, &start, &SoftScore::of(-loss), None)
    };
    Acceptor::<SimpleSol>::enable_adaptive_history(&mut a);
    Acceptor::<SimpleSol>::phase_started(&mut a, &start);
    for loss in [1, i64::MAX, 4] {
        sample(&mut a, loss);
    }
    Acceptor::<SimpleSol>::step_ended(&mut a, &start, None);
    assert_eq!(a.current_temperatures(), &[2.0 / std::f64::consts::LN_2]);

    let scale = 1_i64 << 50;
    for loss in [scale, 1, i64::MAX] {
        sample(&mut a, loss);
    }
    let ceiling = scale as f64 / std::f64::consts::LN_2;
    assert_eq!(a.starting_temperatures, [ceiling]);
    assert_eq!(a.current_temperatures(), &[ceiling * 0.5]);
    sample(&mut a, i64::MAX);

    Acceptor::<SimpleSol>::phase_started(&mut a, &start);
    Acceptor::<SimpleSol>::search_window(&mut a, false);
    assert_eq!(a.starting_temperatures, [0.0]);
    assert_eq!(a.current_temperatures(), &[0.0]);
    assert!(!sample(&mut a, 1));
    assert!(!sample(&mut a, 3));
    assert_eq!(a.current_temperatures(), &[0.0]);
    sample(&mut a, 2);
    assert_eq!(a.current_temperatures(), &[2.0 / std::f64::consts::LN_2]);
}

#[test]
fn zero_temperature_rejects_without_spending_the_soft_draw() {
    let mut a = SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        &[0.0, 1.0],
        1.0,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        42,
    );
    let mut draws = SmallRng::seed_from_u64(42);
    let current = HardSoftScore::of(i64::MAX, i64::MIN + 1);
    let hard_loss = HardSoftScore::of(i64::MIN, i64::MAX);
    let soft_loss = HardSoftScore::of(i64::MAX, i64::MIN);
    Acceptor::<HardSoftSol>::phase_started(&mut a, &current);
    for _ in 0..64 {
        assert!(!Acceptor::<HardSoftSol>::is_accepted(
            &mut a, &current, &hard_loss, None
        ));
        assert_eq!(
            Acceptor::<HardSoftSol>::is_accepted(&mut a, &current, &soft_loss, None),
            draws.random::<f64>() < (-1.0_f64).exp()
        );
        Acceptor::<HardSoftSol>::step_ended(&mut a, &current, None);
    }
}

#[test]
fn no_deterioration_leaves_calibration_and_first_draw_untouched() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        0.5,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 2,
            target_acceptance_probability: 0.5,
            fallback_temperature: 0.0,
        },
        42,
    );
    let low = SoftScore::of(i64::MIN);
    let high = SoftScore::of(i64::MAX);
    Acceptor::<SimpleSol>::enable_adaptive_history(&mut a);
    Acceptor::<SimpleSol>::phase_started(&mut a, &low);
    assert!(Acceptor::<SimpleSol>::is_accepted(
        &mut a, &low, &high, None
    ));
    for progress in [true, false, false] {
        Acceptor::<SimpleSol>::step_ended(&mut a, &high, None);
        Acceptor::<SimpleSol>::search_window(&mut a, progress);
        assert!(Acceptor::<SimpleSol>::is_accepted(
            &mut a, &high, &high, None
        ));
        assert_eq!(a.current_temperatures(), &[0.0]);
        assert_eq!(a.starting_temperatures, [0.0]);
    }
    let loss = SoftScore::of(i64::MAX - 1);
    assert!(!Acceptor::<SimpleSol>::is_accepted(
        &mut a, &high, &loss, None
    ));
    assert_eq!(
        a.calibration_state.as_ref().unwrap().samples_by_level[0],
        [1]
    );
    let mut draws = SmallRng::seed_from_u64(42);
    for _ in 0..16 {
        assert_eq!(
            Acceptor::<SimpleSol>::is_accepted(&mut a, &high, &loss, None),
            draws.random::<f64>() < 0.5
        );
        assert_eq!(a.current_temperatures(), &[1.0 / std::f64::consts::LN_2]);
    }
}

#[test]
fn infeasible_plateau_reheats_only_hard_levels_never_satisfied() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        1.0,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 1,
            target_acceptance_probability: 0.8,
            fallback_temperature: 0.0,
        },
        42,
    );
    let mut draws = SmallRng::seed_from_u64(42);
    let stuck = Levels::of([0, -3], [0, 0]);
    let first_hard_loss = Levels::of([-1, -3], [0, 0]);
    let second_hard_loss = Levels::of([0, -4], [0, 0]);
    Acceptor::<MultiLevelSol>::enable_adaptive_history(&mut a);
    Acceptor::<MultiLevelSol>::phase_started(&mut a, &stuck);
    for loss in [&first_hard_loss, &second_hard_loss] {
        assert_eq!(
            Acceptor::<MultiLevelSol>::is_accepted(&mut a, &stuck, loss, None),
            draws.random::<f64>() < 0.8
        );
    }
    let ceiling = a.starting_temperatures[1];

    // 0.875^40 of the ceiling turns a 0.8 acceptance into about 6e-21.
    for _ in 0..40 {
        Acceptor::<MultiLevelSol>::search_window(&mut a, true);
    }
    let cold = a.current_temperatures[0];
    assert!((-1.0 / a.current_temperatures[1]).exp() < 1e-20);
    for _ in 0..8 {
        Acceptor::<MultiLevelSol>::step_ended(&mut a, &stuck, None);
        Acceptor::<MultiLevelSol>::search_window(&mut a, false);
    }
    assert_eq!(a.current_temperatures[..2], [cold, ceiling]);
    for _ in 0..64 {
        assert_eq!(
            Acceptor::<MultiLevelSol>::is_accepted(&mut a, &stuck, &second_hard_loss, None),
            draws.random::<f64>() < (-1.0 / ceiling).exp()
        );
    }
    assert_eq!(a.rng.random::<u64>(), draws.random::<u64>());

    // Once satisfied, the second level keeps its cooling even if the working
    // solution later steps back into violation.
    let feasible = Levels::of([0, 0], [0, 0]);
    Acceptor::<MultiLevelSol>::step_ended(&mut a, &feasible, None);
    Acceptor::<MultiLevelSol>::search_window(&mut a, true);
    let cooled = a.current_temperatures[1];
    Acceptor::<MultiLevelSol>::step_ended(&mut a, &stuck, None);
    Acceptor::<MultiLevelSol>::search_window(&mut a, false);
    assert_eq!(a.current_temperatures[1], cooled);
    assert!(cooled < ceiling);

    // A new phase judges the levels from its own starting score.
    Acceptor::<MultiLevelSol>::phase_started(&mut a, &stuck);
    Acceptor::<MultiLevelSol>::is_accepted(&mut a, &stuck, &second_hard_loss, None);
    Acceptor::<MultiLevelSol>::search_window(&mut a, true);
    Acceptor::<MultiLevelSol>::search_window(&mut a, false);
    assert_eq!(a.current_temperatures[1], ceiling);
}

#[test]
fn a_satisfied_hard_level_stays_cool_below_a_violated_one() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        1.0,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 1,
            target_acceptance_probability: 0.8,
            fallback_temperature: 0.0,
        },
        42,
    );
    let second_met = Levels::of([-3, 0], [0, 0]);
    Acceptor::<MultiLevelSol>::enable_adaptive_history(&mut a);
    Acceptor::<MultiLevelSol>::phase_started(&mut a, &second_met);
    for loss in [Levels::of([-4, 0], [0, 0]), Levels::of([-3, -1], [0, 0])] {
        Acceptor::<MultiLevelSol>::is_accepted(&mut a, &second_met, &loss, None);
    }
    let ceiling = a.starting_temperatures[0];
    assert_eq!(a.starting_temperatures[..2], [ceiling, ceiling]);

    // Later steps meet the first level only while breaking the second, so no
    // single score ever satisfies both.
    let first_met = Levels::of([0, -1], [0, 0]);
    for (step, first_reheats) in [(second_met, true), (first_met, false)] {
        Acceptor::<MultiLevelSol>::step_ended(&mut a, &step, None);
        for _ in 0..4 {
            Acceptor::<MultiLevelSol>::search_window(&mut a, true);
        }
        let cooled = [a.current_temperatures[0], a.current_temperatures[1]];
        assert!(cooled.iter().all(|&t| t < ceiling));
        for _ in 0..16 {
            Acceptor::<MultiLevelSol>::search_window(&mut a, false);
        }
        let first = if first_reheats { ceiling } else { cooled[0] };
        assert_eq!(a.current_temperatures[..2], [first, cooled[1]]);
    }
}

#[test]
fn changed_facts_swap_hard_protection_and_restart_both_samples() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        0.5,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 3,
            target_acceptance_probability: 0.5,
            fallback_temperature: 0.0,
        },
        42,
    );
    let mut draws = SmallRng::seed_from_u64(42);
    Acceptor::<MultiLevelSol>::enable_adaptive_history(&mut a);
    for (hard, scale) in [([0, -3], 64), ([-2, 0], 2)] {
        let start = Levels::of(hard, [0, 0]);
        Acceptor::<MultiLevelSol>::phase_started(&mut a, &start);
        Acceptor::<MultiLevelSol>::search_window(&mut a, false);
        assert_eq!(a.current_temperatures(), &[0.0; 4]);
        for (level, current) in hard.into_iter().enumerate() {
            let accept = |a: &mut SimulatedAnnealingAcceptor<'_>, value| {
                let mut next = hard;
                next[level] = value;
                let score = Levels::of(next, [0, 0]);
                Acceptor::<MultiLevelSol>::is_accepted(a, &start, &score, None)
            };
            let loss = current - scale;
            assert!(accept(&mut a, current));
            assert!(!accept(&mut a, i64::MIN));
            assert!(!accept(&mut a, loss));
            assert_eq!(a.current_temperatures()[level], 0.0);
            assert_eq!(accept(&mut a, loss), draws.random::<f64>() < 0.5);
            // Leave an extreme observation pending in each level at restart.
            assert!(!accept(&mut a, i64::MIN));
            let _ = draws.random::<f64>();
        }
        Acceptor::<MultiLevelSol>::step_ended(&mut a, &start, None);
        for _ in 0..8 {
            Acceptor::<MultiLevelSol>::search_window(&mut a, false);
        }
        let ceiling = scale as f64 / std::f64::consts::LN_2;
        let expected = hard.map(|h| if h < 0 { ceiling } else { ceiling * 0.5 });
        assert_eq!(a.current_temperatures()[..2], expected);
    }
    assert_eq!(a.rng.random::<u64>(), draws.random::<u64>());
}

#[test]
fn explicit_annealing_ignores_plateaus_on_violated_hard_levels() {
    let stuck = Levels::of([-3, -3], [0, 0]);
    let losses = [
        Levels::of([-4, -3], [0, 0]),
        Levels::of([-3, -4], [0, 0]),
        Levels::of([-3, -3], [-1, 0]),
    ];
    let trace = |levels: Option<&[f64]>, adaptive: bool, windows: bool| {
        let policy = HardRegressionPolicy::TemperatureControlled;
        let mut a = match levels {
            Some(levels) => SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
                levels, 0.5, 0.0, policy, 42,
            ),
            None => SimulatedAnnealingAcceptor::with_calibration_and_seed(
                0.5,
                0.0,
                policy,
                SimulatedAnnealingCalibration {
                    sample_size: 2,
                    target_acceptance_probability: 0.8,
                    fallback_temperature: 1.0,
                },
                42,
            ),
        };
        if adaptive {
            Acceptor::<MultiLevelSol>::enable_adaptive_history(&mut a);
        }
        let mut steps = Vec::new();
        for _ in 0..2 {
            Acceptor::<MultiLevelSol>::phase_started(&mut a, &stuck);
            for _ in 0..12 {
                let accepted = losses.map(|loss| {
                    Acceptor::<MultiLevelSol>::is_accepted(&mut a, &stuck, &loss, None)
                });
                Acceptor::<MultiLevelSol>::step_ended(&mut a, &stuck, None);
                if windows {
                    Acceptor::<MultiLevelSol>::search_window(&mut a, false);
                }
                steps.push((accepted, a.current_temperatures().to_vec()));
            }
        }
        (steps, a.rng.random::<u64>())
    };
    let levels = [4.0; 4];
    // Fixed temperatures refuse adaptation even when it is requested.
    for adaptive in [false, true] {
        assert_eq!(
            trace(Some(&levels), adaptive, true),
            trace(Some(&levels), false, false)
        );
    }
    assert_eq!(trace(None, false, true), trace(None, false, false));
    // The same plateaus do reheat an adaptive default.
    assert_ne!(trace(None, true, true), trace(None, true, false));
}
