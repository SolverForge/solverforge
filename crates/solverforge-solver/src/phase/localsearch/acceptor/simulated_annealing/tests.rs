use super::*;
use crate::phase::localsearch::HillClimbingAcceptor;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{HardSoftScore, SoftScore};

#[derive(Clone, Debug)]
struct SimpleSol {
    score: Option<SoftScore>,
}

impl PlanningSolution for SimpleSol {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[derive(Clone, Debug)]
struct HardSoftSol {
    score: Option<HardSoftScore>,
}

impl PlanningSolution for HardSoftSol {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

/// A one-level acceptor with a fixed seed, for `SoftScore` solutions.
fn single_level(temperature: f64, decay_rate: f64) -> SimulatedAnnealingAcceptor {
    SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        vec![temperature],
        decay_rate,
        DEFAULT_HILL_CLIMBING_TEMPERATURE,
        HardRegressionPolicy::TemperatureControlled,
        42,
    )
}

#[test]
fn accepts_improving_and_equal_moves() {
    let mut acceptor = single_level(1000.0, 0.99);
    let last = SoftScore::of(-10);
    assert!(Acceptor::<SimpleSol>::is_accepted(
        &mut acceptor,
        &last,
        &SoftScore::of(-5),
        None,
    ));
    assert!(Acceptor::<SimpleSol>::is_accepted(
        &mut acceptor,
        &last,
        &last,
        None,
    ));
}

#[test]
fn single_level_high_temperature_accepts_most_worsening_moves() {
    let mut acceptor = single_level(1_000_000.0, 0.99);
    Acceptor::<SimpleSol>::phase_started(&mut acceptor, &SoftScore::of(0));
    let last = SoftScore::of(-10);
    let worse = SoftScore::of(-11);
    let mut accepted = 0;
    for _ in 0..100 {
        if Acceptor::<SimpleSol>::is_accepted(&mut acceptor, &last, &worse, None) {
            accepted += 1;
        }
    }
    assert!(accepted > 90);
}

#[test]
fn single_level_low_temperature_rejects_most_worsening_moves() {
    let mut acceptor = single_level(0.001, 0.99);
    Acceptor::<SimpleSol>::phase_started(&mut acceptor, &SoftScore::of(0));
    let last = SoftScore::of(-10);
    let worse = SoftScore::of(-20);
    let mut accepted = 0;
    for _ in 0..100 {
        if Acceptor::<SimpleSol>::is_accepted(&mut acceptor, &last, &worse, None) {
            accepted += 1;
        }
    }
    assert!(accepted < 5);
}

#[test]
fn temperature_decays_each_step_until_hill_climbing_threshold() {
    let mut acceptor = SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        vec![100.0],
        0.5,
        20.0,
        HardRegressionPolicy::TemperatureControlled,
        42,
    );
    Acceptor::<SimpleSol>::phase_started(&mut acceptor, &SoftScore::of(0));
    assert!((acceptor.current_temperature_for_level(0) - 100.0).abs() < f64::EPSILON);
    Acceptor::<SimpleSol>::step_ended(&mut acceptor, &SoftScore::of(0), None);
    assert!((acceptor.current_temperature_for_level(0) - 50.0).abs() < f64::EPSILON);
    Acceptor::<SimpleSol>::step_ended(&mut acceptor, &SoftScore::of(0), None);
    assert!((acceptor.current_temperature_for_level(0) - 25.0).abs() < f64::EPSILON);
    Acceptor::<SimpleSol>::step_ended(&mut acceptor, &SoftScore::of(0), None);
    assert!((acceptor.current_temperature_for_level(0) - 20.0).abs() < f64::EPSILON);
}

#[test]
fn huge_soft_improvement_does_not_mask_hard_regression() {
    let mut acceptor = SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        vec![1.0e-9, 1.0e12],
        1.0,
        1.0e-9,
        HardRegressionPolicy::TemperatureControlled,
        42,
    );
    Acceptor::<HardSoftSol>::phase_started(&mut acceptor, &HardSoftScore::of(-10, -1_000_000));

    let last = HardSoftScore::of(-10, -1_000_000);
    let worse_hard_better_soft = HardSoftScore::of(-11, 0);
    for _ in 0..100 {
        assert!(!Acceptor::<HardSoftSol>::is_accepted(
            &mut acceptor,
            &last,
            &worse_hard_better_soft,
            None,
        ));
    }
}

#[test]
fn hard_improvement_with_soft_regression_is_accepted_as_improving() {
    let mut acceptor = SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        vec![0.0, 0.0],
        1.0,
        DEFAULT_HILL_CLIMBING_TEMPERATURE,
        HardRegressionPolicy::TemperatureControlled,
        42,
    );
    let last = HardSoftScore::of(-2, 0);
    let better_hard_worse_soft = HardSoftScore::of(-1, -1_000_000);
    assert!(Acceptor::<HardSoftSol>::is_accepted(
        &mut acceptor,
        &last,
        &better_hard_worse_soft,
        None,
    ));
}

#[test]
fn unchanged_hard_soft_regression_uses_soft_temperature() {
    let mut acceptor = SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        vec![0.0, 1_000_000.0],
        1.0,
        1.0e-9,
        HardRegressionPolicy::TemperatureControlled,
        42,
    );
    Acceptor::<HardSoftSol>::phase_started(&mut acceptor, &HardSoftScore::of(0, 0));
    let last = HardSoftScore::of(0, -10);
    let worse_soft = HardSoftScore::of(0, -11);
    let mut accepted = 0;
    for _ in 0..100 {
        if Acceptor::<HardSoftSol>::is_accepted(&mut acceptor, &last, &worse_soft, None) {
            accepted += 1;
        }
    }
    assert!(accepted > 90);
}

#[test]
fn never_accept_hard_regression_policy_rejects_hard_regressions_at_high_temperature() {
    let mut acceptor = SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        vec![1.0e12, 1.0e12],
        1.0,
        1.0e-9,
        HardRegressionPolicy::NeverAcceptHardRegression,
        42,
    );
    Acceptor::<HardSoftSol>::phase_started(&mut acceptor, &HardSoftScore::of(0, 0));
    assert!(!Acceptor::<HardSoftSol>::is_accepted(
        &mut acceptor,
        &HardSoftScore::of(-10, 0),
        &HardSoftScore::of(-11, 10_000),
        None,
    ));
}

#[test]
fn cooled_simulated_annealing_matches_hill_climbing() {
    let mut annealing = SimulatedAnnealingAcceptor::with_level_temperatures_and_seed(
        vec![100.0, 100.0],
        0.1,
        1.1,
        HardRegressionPolicy::TemperatureControlled,
        42,
    );
    let mut hill = HillClimbingAcceptor::new();
    let initial = HardSoftScore::of(0, 0);
    Acceptor::<HardSoftSol>::phase_started(&mut annealing, &initial);
    Acceptor::<HardSoftSol>::phase_started(&mut hill, &initial);
    for _ in 0..3 {
        Acceptor::<HardSoftSol>::step_ended(&mut annealing, &initial, None);
    }

    for (last, candidate) in [
        (HardSoftScore::of(0, 0), HardSoftScore::of(0, -1)),
        (HardSoftScore::of(-1, 0), HardSoftScore::of(-2, 10_000)),
        (HardSoftScore::of(-1, 0), HardSoftScore::of(0, -10_000)),
    ] {
        assert_eq!(
            Acceptor::<HardSoftSol>::is_accepted(&mut annealing, &last, &candidate, None),
            Acceptor::<HardSoftSol>::is_accepted(&mut hill, &last, &candidate, None),
        );
    }
}

#[test]
fn sampled_calibration_derives_temperatures_per_level() {
    let calibration = SimulatedAnnealingCalibration {
        sample_size: 2,
        target_acceptance_probability: 0.5,
        fallback_temperature: 1.0,
    };
    let mut acceptor = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        1.0,
        1.0e-9,
        HardRegressionPolicy::TemperatureControlled,
        calibration,
        42,
    );
    Acceptor::<HardSoftSol>::phase_started(&mut acceptor, &HardSoftScore::of(0, 0));

    assert!(!Acceptor::<HardSoftSol>::is_accepted(
        &mut acceptor,
        &HardSoftScore::of(0, 0),
        &HardSoftScore::of(-4, 0),
        None,
    ));
    let _ = Acceptor::<HardSoftSol>::is_accepted(
        &mut acceptor,
        &HardSoftScore::of(0, 0),
        &HardSoftScore::of(0, -10),
        None,
    );

    assert!(acceptor.current_temperature_for_level(0) > 5.0);
    assert!(acceptor.current_temperature_for_level(1) > 14.0);
}

#[test]
fn repeatable_seeded_calibration_across_extreme_losses() {
    let trace = |seed| {
        let mut a = SimulatedAnnealingAcceptor::auto_calibrate_with_seed(1.0, seed);
        let start = SoftScore::of(i64::MAX);
        let end = SoftScore::of(i64::MIN);
        Acceptor::<SimpleSol>::enable_adaptive_history(&mut a);
        Acceptor::<SimpleSol>::phase_started(&mut a, &start);
        let config = SimulatedAnnealingCalibration::default();
        let expected = u64::MAX as f64 / -config.target_acceptance_probability.ln();
        let mut decisions = Vec::new();
        for i in 1..=3 * config.sample_size {
            let accepted = Acceptor::<SimpleSol>::is_accepted(&mut a, &start, &end, None);
            if i < config.sample_size {
                assert!(!accepted);
            } else {
                assert_eq!(a.current_temperature_for_level(0), expected);
                decisions.push(accepted);
            }
        }
        assert!(a.calibration_state.unwrap().samples_by_level[0].is_empty());
        decisions
    };
    let first = trace(42);
    assert_eq!(first, trace(42));
    assert_ne!(first, trace(43));
}

#[test]
fn extreme_operands_and_hard_veto() {
    let hi = HardSoftScore::of(i64::MAX, i64::MIN);
    let lo = HardSoftScore::of(i64::MIN, i64::MAX);
    assert!(worsening_distance_at_first_difference(&lo, &hi).is_none());
    let (level, distance) = worsening_distance_at_first_difference(&hi, &lo).unwrap();
    assert_eq!(level, 0);
    assert_eq!(distance, u64::MAX);
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        1.0,
        0.0,
        HardRegressionPolicy::NeverAcceptHardRegression,
        Default::default(),
        42,
    );
    Acceptor::<HardSoftSol>::enable_adaptive_history(&mut a);
    Acceptor::<HardSoftSol>::phase_started(&mut a, &hi);
    assert!(!Acceptor::<HardSoftSol>::is_accepted(
        &mut a, &hi, &lo, None
    ));
    assert!(Acceptor::<HardSoftSol>::is_accepted(&mut a, &lo, &hi, None));
    assert!(a
        .calibration_state
        .unwrap()
        .samples_by_level
        .iter()
        .all(Vec::is_empty));
}

#[test]
fn outlier_cannot_dominate_temperature() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        1.0,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 5,
            target_acceptance_probability: 0.5,
            fallback_temperature: 0.0,
        },
        42,
    );
    Acceptor::<SimpleSol>::enable_adaptive_history(&mut a);
    let start = SoftScore::of(0);
    Acceptor::<SimpleSol>::phase_started(&mut a, &start);
    for _ in 0..10 {
        assert!(Acceptor::<SimpleSol>::is_accepted(
            &mut a, &start, &start, None
        ));
        Acceptor::<SimpleSol>::step_ended(&mut a, &start, None);
        Acceptor::<SimpleSol>::search_window(&mut a, false);
        assert_eq!(a.current_temperature_for_level(0), 0.0);
    }
    for scale in [2, 8, 3] {
        for loss in [scale, scale, 1_000_000_000, scale, scale] {
            Acceptor::<SimpleSol>::is_accepted(&mut a, &start, &SoftScore::of(-loss), None);
        }
        let typical = scale as f64 / std::f64::consts::LN_2;
        assert_eq!(a.starting_temperatures[0], typical);
        let old = a.current_temperatures[0];
        Acceptor::<SimpleSol>::search_window(&mut a, true);
        assert!(a.current_temperatures[0] < old);
        for _ in 0..100 {
            Acceptor::<SimpleSol>::search_window(&mut a, false);
        }
        assert_eq!(a.current_temperatures[0], typical);
    }
}

#[test]
fn feasible_plateau_reheats_only_the_objective() {
    let mut a = SimulatedAnnealingAcceptor::auto_calibrate_with_seed(1.0, 42);
    Acceptor::<HardSoftSol>::enable_adaptive_history(&mut a);
    let start = HardSoftScore::of(0, 0);
    Acceptor::<HardSoftSol>::phase_started(&mut a, &start);
    for _ in 0..SimulatedAnnealingCalibration::default().sample_size {
        for loss in [HardSoftScore::of(-2, 100), HardSoftScore::of(0, -3)] {
            Acceptor::<HardSoftSol>::is_accepted(&mut a, &start, &loss, None);
        }
    }
    Acceptor::<HardSoftSol>::search_window(&mut a, true);
    let hard = a.current_temperatures[0];
    let soft = a.current_temperatures[1];
    assert!(hard > 0.0 && hard < a.starting_temperatures[0]);
    assert!(soft > 0.0 && soft < a.starting_temperatures[1]);
    for _ in 0..16 {
        Acceptor::<HardSoftSol>::search_window(&mut a, false);
    }
    assert_eq!(a.current_temperatures[0], hard);
    assert_eq!(a.current_temperatures[1], a.starting_temperatures[1]);
}

#[test]
fn fixed_decay_trace_preserved() {
    let mut a = single_level(5.0, 0.98);
    let mut rng = SmallRng::seed_from_u64(42);
    let start = SoftScore::of(0);
    Acceptor::<SimpleSol>::phase_started(&mut a, &start);
    let mut t: f64 = 5.0;
    for i in 0..128 {
        Acceptor::<SimpleSol>::search_window(&mut a, i % 2 == 0);
        assert_eq!(
            Acceptor::<SimpleSol>::is_accepted(&mut a, &start, &SoftScore::of(-1), None),
            rng.random::<f64>() < (-1.0 / t).exp()
        );
        Acceptor::<SimpleSol>::step_ended(&mut a, &start, None);
        t *= 0.98;
    }
}

#[test]
fn sparse_levels_calibrate_independently_across_rejected_steps() {
    let mut a = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        1.0,
        0.0,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 4,
            target_acceptance_probability: 0.5,
            fallback_temperature: 0.0,
        },
        42,
    );
    let mut draws = SmallRng::seed_from_u64(42);
    let start = HardSoftScore::of(0, 0);
    let hard = HardSoftScore::of(-7, 100);
    let soft = HardSoftScore::of(0, -2);
    Acceptor::<HardSoftSol>::enable_adaptive_history(&mut a);
    Acceptor::<HardSoftSol>::phase_started(&mut a, &start);
    let buffers = |a: &SimulatedAnnealingAcceptor| {
        let levels = &a.calibration_state.as_ref().unwrap().samples_by_level;
        assert!(levels.iter().all(|v| v.capacity() >= 4));
        [levels[0].as_ptr(), levels[1].as_ptr()]
    };
    let original = buffers(&a);
    for _ in 0..3 {
        for score in [hard, soft] {
            assert!(!Acceptor::<HardSoftSol>::is_accepted(
                &mut a, &start, &score, None
            ));
        }
        Acceptor::<HardSoftSol>::step_ended(&mut a, &start, None);
        Acceptor::<HardSoftSol>::search_window(&mut a, false);
        assert_eq!(a.current_temperatures, [0.0, 0.0]);
    }
    for _ in 0..9 {
        assert_eq!(
            Acceptor::<HardSoftSol>::is_accepted(&mut a, &start, &soft, None),
            draws.random::<f64>() < 0.5
        );
        assert_eq!(a.current_temperature_for_level(0), 0.0);
        assert_eq!(
            a.current_temperature_for_level(1),
            2.0 / std::f64::consts::LN_2
        );
    }
    assert_eq!(
        Acceptor::<HardSoftSol>::is_accepted(&mut a, &start, &hard, None),
        draws.random::<f64>() < 0.5
    );
    assert_eq!(
        a.current_temperature_for_level(0),
        7.0 / std::f64::consts::LN_2
    );
    Acceptor::<HardSoftSol>::is_accepted(&mut a, &start, &soft, None);
    Acceptor::<HardSoftSol>::phase_started(&mut a, &start);
    assert!(a.calibration_state.as_ref().unwrap().samples_by_level[1].is_empty());
    assert_eq!(buffers(&a), original);
    assert_eq!(a.current_temperatures, [0.0, 0.0]);
    assert!(!Acceptor::<HardSoftSol>::is_accepted(
        &mut a, &start, &hard, None
    ));
}

#[test]
fn calibration_uses_the_full_worsening_distance() {
    let mut acceptor = SimulatedAnnealingAcceptor::with_calibration_and_seed(
        1.0,
        DEFAULT_HILL_CLIMBING_TEMPERATURE,
        HardRegressionPolicy::TemperatureControlled,
        SimulatedAnnealingCalibration {
            sample_size: 1,
            target_acceptance_probability: 0.5,
            fallback_temperature: 1.0,
        },
        42,
    );
    let last = SoftScore::of(i64::MAX);
    Acceptor::<SimpleSol>::phase_started(&mut acceptor, &last);
    let _ =
        Acceptor::<SimpleSol>::is_accepted(&mut acceptor, &last, &SoftScore::of(i64::MIN), None);

    let expected = u64::MAX as f64 / 0.5_f64.ln().abs();
    assert!((acceptor.current_temperature_for_level(0) / expected - 1.0).abs() < 1e-12);
}

#[test]
fn full_range_drop_uses_the_configured_temperature() {
    let last = SoftScore::of(i64::MAX);
    let next = SoftScore::of(i64::MIN);
    for (temperature, expected) in [(1.0, false), (f64::MAX, true)] {
        let mut acceptor = single_level(temperature, 1.0);
        Acceptor::<SimpleSol>::phase_started(&mut acceptor, &last);
        assert_eq!(
            Acceptor::<SimpleSol>::is_accepted(&mut acceptor, &last, &next, None),
            expected
        );
    }
}
