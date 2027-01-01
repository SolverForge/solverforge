use super::*;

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
