use super::*;
use crate::builder::local_search_policy::validate_acceptor_for;
use crate::builder::local_search_policy::ConfigValueError;
use solverforge_config::{
    AcceptorConfig, DiversifiedLateAcceptanceConfig, GreatDelugeConfig, HardRegressionPolicyConfig,
    LateAcceptanceConfig, SimulatedAnnealingCalibrationConfig, SimulatedAnnealingConfig,
    StepCountingHillClimbingConfig, TabuSearchConfig,
};
use solverforge_core::score::{HardSoftScore, SoftScore};
use std::any::Any;

/// Compiles and builds an acceptor the way the runtime does.
fn build_acceptor<S: PlanningSolution>(
    config: &AcceptorConfig,
) -> Result<AnyAcceptor<'_, S>, ConfigValueError>
where
    S::Score: Score + ParseableScore,
{
    validate_acceptor_for::<S>(config)?;
    Ok(build_validated_acceptor(config, None))
}

#[derive(Clone, Debug)]
struct TestSolution {
    score: Option<SoftScore>,
}

#[derive(Clone, Debug)]
struct HardSoftTestSolution {
    score: Option<HardSoftScore>,
}

impl PlanningSolution for HardSoftTestSolution {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

impl PlanningSolution for TestSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[test]
fn test_acceptor_builder_hill_climbing() {
    let config = AcceptorConfig::HillClimbing {};
    let _acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
}

#[test]
fn test_acceptor_builder_tabu_search() {
    let config = AcceptorConfig::TabuSearch(TabuSearchConfig {
        entity_tabu_size: Some(10),
        ..Default::default()
    });
    let _acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => match payload.downcast::<&'static str>() {
            Ok(message) => (*message).to_string(),
            Err(_) => "<non-string panic>".to_string(),
        },
    }
}

#[test]
fn test_acceptor_builder_tabu_search_normalizes_default_to_move_tabu() {
    let config = AcceptorConfig::TabuSearch(TabuSearchConfig::default());
    let acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
    let rendered = format!("{acceptor:?}");

    assert!(rendered.contains("move_tabu_size: Some(10)"));
    assert!(rendered.contains("entity_tabu_size: None"));
    assert!(rendered.contains("value_tabu_size: None"));
    assert!(rendered.contains("undo_move_tabu_size: None"));
    assert!(rendered.contains("aspiration_enabled: true"));
}

#[test]
fn test_acceptor_builder_tabu_search_rejects_zero_sizes() {
    for (field_name, config) in [
        (
            "entity_tabu_size",
            TabuSearchConfig {
                entity_tabu_size: Some(0),
                ..Default::default()
            },
        ),
        (
            "value_tabu_size",
            TabuSearchConfig {
                value_tabu_size: Some(0),
                ..Default::default()
            },
        ),
        (
            "move_tabu_size",
            TabuSearchConfig {
                move_tabu_size: Some(0),
                ..Default::default()
            },
        ),
        (
            "undo_move_tabu_size",
            TabuSearchConfig {
                undo_move_tabu_size: Some(0),
                ..Default::default()
            },
        ),
    ] {
        let config = AcceptorConfig::TabuSearch(config);
        let error =
            build_acceptor::<TestSolution>(&config).expect_err("zero tabu size must be rejected");
        assert_eq!(error.field(), field_name);
        assert_eq!(error.message(), "must be greater than 0");
    }
}

#[test]
fn tabu_search_acceptor_rejects_zero_size() {
    let result = std::panic::catch_unwind(|| {
        let _ = TabuSearchAcceptor::<TestSolution>::new(TabuSearchPolicy::move_only(0));
    });
    let message = panic_message(result.expect_err("zero tabu size must panic"));
    assert_eq!(
        message,
        "tabu_search field `move_tabu_size` must be greater than 0"
    );
}

#[test]
fn test_acceptor_builder_simulated_annealing() {
    let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
        level_temperatures: Some(vec![2.0]),
        decay_rate: None,
        hill_climbing_temperature: None,
        hard_regression_policy: None,
        calibration: None,
    });
    let _acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
}

#[test]
fn test_acceptor_builder_simulated_annealing_accepts_fractional_level_temperature() {
    let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
        level_temperatures: Some(vec![2.5]),
        decay_rate: None,
        hill_climbing_temperature: None,
        hard_regression_policy: None,
        calibration: None,
    });
    let _acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
}

#[test]
fn test_acceptor_builder_simulated_annealing_accepts_hard_regression_policy() {
    let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
        level_temperatures: Some(vec![2.5, 100.0]),
        hard_regression_policy: Some(HardRegressionPolicyConfig::NeverAcceptHardRegression),
        ..Default::default()
    });
    let acceptor: AnyAcceptor<HardSoftTestSolution> = build_acceptor(&config).unwrap();
    assert!(format!("{acceptor:?}").contains("NeverAcceptHardRegression"));
}

#[test]
fn test_acceptor_builder_simulated_annealing_rejects_wrong_temperature_level_count() {
    let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
        level_temperatures: Some(vec![2.5]),
        ..Default::default()
    });
    let error = build_acceptor::<HardSoftTestSolution>(&config)
        .expect_err("wrong level count must be rejected");
    assert_eq!(error.field(), "level_temperatures");
    assert_eq!(
        error.message(),
        "must have one temperature per score level (2), found 1"
    );
}

#[test]
fn test_acceptor_builder_simulated_annealing_rejects_invalid_decay_rate() {
    for decay_rate in [0.0, -0.5, 1.5, f64::NAN, f64::INFINITY] {
        let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
            decay_rate: Some(decay_rate),
            ..Default::default()
        });
        let error = build_acceptor::<TestSolution>(&config)
            .expect_err("invalid decay rate must be rejected");
        assert_eq!(error.field(), "decay_rate");
        assert!(error.message().starts_with("must be finite and in (0, 1]"));
    }
}

#[test]
fn test_acceptor_builder_simulated_annealing_rejects_invalid_temperatures() {
    let cases = [
        (
            SimulatedAnnealingConfig {
                hill_climbing_temperature: Some(-1.0),
                ..Default::default()
            },
            "hill_climbing_temperature",
        ),
        (
            SimulatedAnnealingConfig {
                level_temperatures: Some(vec![f64::NAN]),
                ..Default::default()
            },
            "level_temperatures",
        ),
        (
            SimulatedAnnealingConfig {
                calibration: Some(SimulatedAnnealingCalibrationConfig {
                    sample_size: Some(0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            "calibration.sample_size",
        ),
        (
            SimulatedAnnealingConfig {
                calibration: Some(SimulatedAnnealingCalibrationConfig {
                    fallback_temperature: Some(f64::INFINITY),
                    ..Default::default()
                }),
                ..Default::default()
            },
            "calibration.fallback_temperature",
        ),
    ];
    for (config, field) in cases {
        let config = AcceptorConfig::SimulatedAnnealing(config);
        let error = build_acceptor::<TestSolution>(&config)
            .expect_err("invalid temperature must be rejected");
        assert_eq!(error.field(), field);
    }
}

#[test]
fn test_acceptor_builder_simulated_annealing_rejects_invalid_calibration_probability() {
    for probability in [0.0, 1.0, f64::NAN] {
        let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
            calibration: Some(SimulatedAnnealingCalibrationConfig {
                target_acceptance_probability: Some(probability),
                ..Default::default()
            }),
            ..Default::default()
        });
        let error = build_acceptor::<TestSolution>(&config)
            .expect_err("invalid calibration probability must be rejected");
        assert_eq!(error.field(), "calibration.target_acceptance_probability");
        assert!(error.message().starts_with("must be in (0, 1)"));
    }
}

#[test]
fn test_acceptor_builder_late_acceptance() {
    let config = AcceptorConfig::LateAcceptance(LateAcceptanceConfig {
        late_acceptance_size: Some(500),
    });
    let _acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
}

#[test]
fn test_acceptor_builder_late_acceptance_rejects_zero_size() {
    for config in [
        AcceptorConfig::LateAcceptance(LateAcceptanceConfig {
            late_acceptance_size: Some(0),
        }),
        AcceptorConfig::DiversifiedLateAcceptance(DiversifiedLateAcceptanceConfig {
            late_acceptance_size: Some(0),
        }),
    ] {
        let error = build_acceptor::<TestSolution>(&config)
            .expect_err("zero late acceptance size must be rejected");
        assert_eq!(error.field(), "late_acceptance_size");
        assert_eq!(
            error.to_string(),
            "`late_acceptance_size` must be greater than 0"
        );
    }
}

#[test]
fn step_counting_hill_climbing_rejects_a_zero_step_count_limit() {
    let config = AcceptorConfig::StepCountingHillClimbing(StepCountingHillClimbingConfig {
        step_count_limit: Some(0),
    });
    let error = build_acceptor::<TestSolution>(&config).expect_err("zero is rejected");
    assert_eq!(error.field(), "step_count_limit");
    assert_eq!(error.message(), "must be greater than 0");

    let config = AcceptorConfig::StepCountingHillClimbing(StepCountingHillClimbingConfig {
        step_count_limit: Some(1),
    });
    assert!(build_acceptor::<TestSolution>(&config).is_ok());
}

#[test]
fn great_deluge_rejects_a_ratio_that_does_not_rise() {
    for ratio in [0.0, -0.1, f64::NAN, f64::INFINITY] {
        let config = AcceptorConfig::GreatDeluge(GreatDelugeConfig {
            water_level_increase_ratio: Some(ratio),
        });
        let error = build_acceptor::<TestSolution>(&config).expect_err("invalid ratio");
        assert_eq!(error.field(), "water_level_increase_ratio");
        assert!(error
            .message()
            .starts_with("must be finite and greater than 0"));
    }
    let config = AcceptorConfig::GreatDeluge(GreatDelugeConfig {
        water_level_increase_ratio: Some(0.01),
    });
    assert!(build_acceptor::<TestSolution>(&config).is_ok());
}

#[test]
fn simulated_annealing_rejects_calibration_beside_level_temperatures() {
    let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
        level_temperatures: Some(vec![1.0]),
        calibration: Some(SimulatedAnnealingCalibrationConfig::default()),
        ..Default::default()
    });
    let error = build_acceptor::<TestSolution>(&config).expect_err("exclusive keys");
    assert_eq!(error.field(), "calibration");
}

/// Whether `acceptor` takes a move from `last_step` to `candidate`.
fn accepts<S: PlanningSolution>(
    acceptor: &mut AnyAcceptor<S>,
    last_step: S::Score,
    candidate: S::Score,
) -> bool
where
    S::Score: Score,
{
    Acceptor::<S>::is_accepted(acceptor, &last_step, &candidate, None)
}

#[test]
fn step_counting_hill_climbing_accepts_worse_moves_for_step_count_limit_steps() {
    let config = AcceptorConfig::StepCountingHillClimbing(StepCountingHillClimbingConfig {
        step_count_limit: Some(3),
    });
    let mut acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
    let zero = SoftScore::of(0);
    Acceptor::<TestSolution>::phase_started(&mut acceptor, &zero);
    for _ in 0..2 {
        Acceptor::<TestSolution>::step_ended(&mut acceptor, &zero, None);
    }
    assert!(accepts(&mut acceptor, zero, SoftScore::of(-1)));

    Acceptor::<TestSolution>::step_ended(&mut acceptor, &zero, None);
    assert!(!accepts(&mut acceptor, zero, SoftScore::of(-1)));
    assert!(accepts(&mut acceptor, zero, SoftScore::of(1)));
}

#[test]
fn great_deluge_raises_the_water_level_by_the_configured_ratio() {
    // From -100 at a ratio of 0.5, one step raises the water level to -50.
    let config = AcceptorConfig::GreatDeluge(GreatDelugeConfig {
        water_level_increase_ratio: Some(0.5),
    });
    let mut acceptor: AnyAcceptor<TestSolution> = build_acceptor(&config).unwrap();
    Acceptor::<TestSolution>::phase_started(&mut acceptor, &SoftScore::of(-100));
    Acceptor::<TestSolution>::step_ended(&mut acceptor, &SoftScore::of(-40), None);

    assert!(accepts(
        &mut acceptor,
        SoftScore::of(-40),
        SoftScore::of(-50)
    ));
    assert!(!accepts(
        &mut acceptor,
        SoftScore::of(-40),
        SoftScore::of(-51)
    ));
}

#[test]
fn simulated_annealing_hard_regression_policy_decides_hard_regressions() {
    // At these temperatures a one-point regression is accepted with
    // probability exp(-1e-12).
    let hot = |policy| {
        AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
            level_temperatures: Some(vec![1.0e12, 1.0e12]),
            hard_regression_policy: policy,
            ..Default::default()
        })
    };
    let regresses = |config: &AcceptorConfig| {
        validate_acceptor_for::<HardSoftTestSolution>(config).unwrap();
        let mut acceptor: AnyAcceptor<HardSoftTestSolution> =
            build_validated_acceptor(config, Some(7));
        let zero = HardSoftScore::of(0, 0);
        Acceptor::<HardSoftTestSolution>::phase_started(&mut acceptor, &zero);
        (
            accepts(&mut acceptor, zero, HardSoftScore::of(-1, 0)),
            accepts(&mut acceptor, zero, HardSoftScore::of(0, -1)),
        )
    };

    assert_eq!(regresses(&hot(None)), (true, true));
    assert_eq!(
        regresses(&hot(Some(
            HardRegressionPolicyConfig::TemperatureControlled
        ))),
        (true, true)
    );
    assert_eq!(
        regresses(&hot(Some(
            HardRegressionPolicyConfig::NeverAcceptHardRegression
        ))),
        (false, true)
    );
}
#[test]
fn simulated_annealing_borrows_seed_and_reuses_cooled_storage_on_restart() {
    let levels = vec![8.0, 40.0];
    let original = levels.as_ptr();
    let config = AcceptorConfig::SimulatedAnnealing(SimulatedAnnealingConfig {
        level_temperatures: Some(levels),
        decay_rate: Some(0.5),
        ..Default::default()
    });
    let zero = HardSoftScore::of(0, 0);
    for seed in [None, Some(7)] {
        let mut acceptor = build_validated_acceptor::<HardSoftTestSolution>(&config, seed);
        let mut cooled = None;
        for _ in 0..2 {
            acceptor.phase_started(&zero);
            let AnyAcceptor::SimulatedAnnealing(sa) = &acceptor else {
                unreachable!()
            };
            assert_eq!(sa.current_temperatures().as_ptr(), original);
            assert_eq!(sa.current_temperatures(), [8.0, 40.0]);
            acceptor.step_ended(&zero, None);
            let AnyAcceptor::SimulatedAnnealing(sa) = &acceptor else {
                unreachable!()
            };
            let current = sa.current_temperatures();
            assert_eq!(current, [4.0, 20.0]);
            assert_ne!(current.as_ptr(), original);
            assert_eq!(*cooled.get_or_insert(current.as_ptr()), current.as_ptr());
        }
    }
}
