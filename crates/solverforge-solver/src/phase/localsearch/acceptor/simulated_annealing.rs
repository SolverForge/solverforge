//! Simulated annealing acceptor with lexicographic score-level temperatures.

use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{Score, ScoreLevel};

use super::Acceptor;
use crate::heuristic::r#move::MoveTabuSignature;

const DEFAULT_DECAY_RATE: f64 = 0.999985;
const DEFAULT_HILL_CLIMBING_TEMPERATURE: f64 = 1.0e-9;
const DEFAULT_CALIBRATION_SAMPLE_SIZE: usize = 128;
const DEFAULT_TARGET_ACCEPTANCE_PROBABILITY: f64 = 0.80;
const DEFAULT_FALLBACK_TEMPERATURE: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HardRegressionPolicy {
    TemperatureControlled,
    NeverAcceptHardRegression,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SimulatedAnnealingCalibration {
    pub sample_size: usize,
    pub target_acceptance_probability: f64,
    pub fallback_temperature: f64,
}

impl Default for SimulatedAnnealingCalibration {
    fn default() -> Self {
        Self {
            sample_size: DEFAULT_CALIBRATION_SAMPLE_SIZE,
            target_acceptance_probability: DEFAULT_TARGET_ACCEPTANCE_PROBABILITY,
            fallback_temperature: DEFAULT_FALLBACK_TEMPERATURE,
        }
    }
}

#[derive(Debug)]
enum TemperatureSeed<'a> {
    PerLevel(&'a [f64]),
    Calibrated(SimulatedAnnealingCalibration),
}

#[derive(Debug)]
struct CalibrationState {
    config: SimulatedAnnealingCalibration,
    samples_by_level: Vec<Vec<u64>>,
    samples_seen: usize,
}

impl CalibrationState {
    fn record(&mut self, level: usize, delta_abs: u64) -> bool {
        self.samples_by_level[level].push(delta_abs);
        self.samples_seen += 1;
        self.samples_seen >= self.config.sample_size
    }

    // Adaptive levels finish independently. A frequent soft-level change
    // must not close a mostly empty hard-level sample.
    fn typical(&mut self, level: usize, loss: u64) -> Option<f64> {
        let samples = &mut self.samples_by_level[level];
        samples.push(loss);
        if samples.len() < self.config.sample_size {
            return None;
        }
        let middle = (samples.len() - 1) / 2;
        let median = *samples.select_nth_unstable(middle).1;
        samples.clear();
        Some(
            (median as f64 / -self.config.target_acceptance_probability.ln())
                .max(self.config.fallback_temperature),
        )
    }

    fn temperatures(&self) -> impl Iterator<Item = f64> + '_ {
        let denominator = -self.config.target_acceptance_probability.ln();
        self.samples_by_level.iter().map(move |samples| {
            if samples.is_empty() {
                self.config.fallback_temperature
            } else {
                let total: u128 = samples.iter().map(|&value| u128::from(value)).sum();
                let mean = total as f64 / samples.len() as f64;
                (mean / denominator).max(self.config.fallback_temperature)
            }
        })
    }
}

/// Simulated annealing acceptor using first-differing-level Boltzmann acceptance.
///
/// Improving or equal moves are accepted unconditionally. Worsening moves are
/// classified by the first score level that differs, and the acceptance probability
/// uses only that level's delta and temperature. Lower-priority levels never mask
/// higher-priority regressions.
#[derive(Debug)]
pub(crate) struct SimulatedAnnealingAcceptor<'a> {
    temperature_seed: TemperatureSeed<'a>,
    starting_temperatures: Vec<f64>,
    current_temperatures: Vec<f64>,
    decay_rate: f64,
    hill_climbing_temperature: f64,
    hard_regression_policy: HardRegressionPolicy,
    calibration_state: Option<CalibrationState>,
    adaptive: bool,
    // Which levels are hard and met by the phase start or some later step.
    // Filled only for adaptive annealing.
    satisfied_hard_levels: Vec<bool>,
    rng: SmallRng,
    level_count: usize,
}

impl<'a> SimulatedAnnealingAcceptor<'a> {
    pub(crate) fn with_level_temperatures_and_seed(
        level_temperatures: &'a [f64],
        decay_rate: f64,
        hill_climbing_temperature: f64,
        hard_regression_policy: HardRegressionPolicy,
        seed: u64,
    ) -> Self {
        Self::from_seed(
            TemperatureSeed::PerLevel(level_temperatures),
            decay_rate,
            hill_climbing_temperature,
            hard_regression_policy,
            SmallRng::seed_from_u64(seed),
        )
    }

    pub(crate) fn with_level_temperatures_and_rng(
        level_temperatures: &'a [f64],
        decay_rate: f64,
        hill_climbing_temperature: f64,
        hard_regression_policy: HardRegressionPolicy,
    ) -> Self {
        Self::from_seed(
            TemperatureSeed::PerLevel(level_temperatures),
            decay_rate,
            hill_climbing_temperature,
            hard_regression_policy,
            SmallRng::from_rng(&mut rand::rng()),
        )
    }

    pub(crate) fn auto_calibrate(decay_rate: f64) -> Self {
        Self::with_calibration(
            decay_rate,
            DEFAULT_HILL_CLIMBING_TEMPERATURE,
            HardRegressionPolicy::TemperatureControlled,
            SimulatedAnnealingCalibration::default(),
        )
    }

    pub(crate) fn auto_calibrate_with_seed(decay_rate: f64, seed: u64) -> Self {
        Self::with_calibration_and_seed(
            decay_rate,
            DEFAULT_HILL_CLIMBING_TEMPERATURE,
            HardRegressionPolicy::TemperatureControlled,
            SimulatedAnnealingCalibration::default(),
            seed,
        )
    }

    pub(crate) fn with_calibration(
        decay_rate: f64,
        hill_climbing_temperature: f64,
        hard_regression_policy: HardRegressionPolicy,
        calibration: SimulatedAnnealingCalibration,
    ) -> Self {
        Self::from_seed(
            TemperatureSeed::Calibrated(calibration),
            decay_rate,
            hill_climbing_temperature,
            hard_regression_policy,
            SmallRng::from_rng(&mut rand::rng()),
        )
    }

    pub(crate) fn with_calibration_and_seed(
        decay_rate: f64,
        hill_climbing_temperature: f64,
        hard_regression_policy: HardRegressionPolicy,
        calibration: SimulatedAnnealingCalibration,
        seed: u64,
    ) -> Self {
        Self::from_seed(
            TemperatureSeed::Calibrated(calibration),
            decay_rate,
            hill_climbing_temperature,
            hard_regression_policy,
            SmallRng::seed_from_u64(seed),
        )
    }

    fn from_seed(
        temperature_seed: TemperatureSeed<'a>,
        decay_rate: f64,
        hill_climbing_temperature: f64,
        hard_regression_policy: HardRegressionPolicy,
        rng: SmallRng,
    ) -> Self {
        Self {
            temperature_seed,
            starting_temperatures: Vec::new(),
            current_temperatures: Vec::new(),
            decay_rate,
            hill_climbing_temperature,
            hard_regression_policy,
            calibration_state: None,
            adaptive: false,
            satisfied_hard_levels: Vec::new(),
            rng,
            level_count: 0,
        }
    }

    // Explicit levels stay borrowed until the first cooling step. A restart
    // discards the cooled values but retains their allocation.
    fn uncooled_seed(&self) -> Option<&'a [f64]> {
        match self.temperature_seed {
            TemperatureSeed::PerLevel(levels) if self.current_temperatures.is_empty() => {
                Some(levels)
            }
            _ => None,
        }
    }

    pub(crate) fn current_temperatures(&self) -> &[f64] {
        self.uncooled_seed().unwrap_or(&self.current_temperatures)
    }

    // Only sampled moves during warm-up need to touch the calibration buffers.
    #[cold]
    fn calibrate(&mut self, level: usize, distance: u64) -> bool {
        let Some(state) = self.calibration_state.as_mut() else {
            return true;
        };
        if !state.record(level, distance) {
            return false;
        }
        self.current_temperatures.clear();
        self.current_temperatures.extend(state.temperatures());
        self.calibration_state = None;
        true
    }
}

impl Default for SimulatedAnnealingAcceptor<'_> {
    fn default() -> Self {
        Self::auto_calibrate(DEFAULT_DECAY_RATE)
    }
}

fn first_differing_level<Sc: Score>(last_step_score: &Sc, move_score: &Sc) -> Option<usize> {
    (0..Sc::levels_count())
        .find(|&level| last_step_score.level_number(level) != move_score.level_number(level))
}

fn satisfies_hard_level<Sc: Score>(score: &Sc, level: usize) -> bool {
    Sc::level_label(level) == ScoreLevel::Hard && score.level_number(level) >= 0
}

fn worsening_distance_at_first_difference<Sc: Score>(
    last_step_score: &Sc,
    move_score: &Sc,
) -> Option<(usize, u64)> {
    let level = first_differing_level(last_step_score, move_score)?;
    let last = last_step_score.level_number(level);
    let next = move_score.level_number(level);
    // The gap between two i64 levels can span the full u64 range.
    (next < last).then_some((level, last.abs_diff(next)))
}

fn assert_temperature(value: f64, field: &str) {
    assert!(
        value.is_finite() && value >= 0.0,
        "{field} must be finite and non-negative"
    );
}

pub(crate) fn assert_simulated_annealing_parameters(
    level_temperatures: Option<&[f64]>,
    level_count: usize,
    decay_rate: f64,
    hill_climbing_temperature: f64,
    calibration: Option<SimulatedAnnealingCalibration>,
) {
    assert!(
        decay_rate.is_finite() && decay_rate > 0.0 && decay_rate <= 1.0,
        "simulated_annealing decay_rate must be finite and in (0, 1]"
    );
    assert_temperature(
        hill_climbing_temperature,
        "simulated_annealing hill_climbing_temperature",
    );
    if let Some(temperatures) = level_temperatures {
        assert_eq!(
            temperatures.len(),
            level_count,
            "simulated_annealing level_temperatures length must match score level count"
        );
        for temperature in temperatures {
            assert_temperature(*temperature, "simulated_annealing level_temperatures");
        }
    }
    if let Some(calibration) = calibration {
        assert!(
            calibration.sample_size > 0,
            "simulated_annealing calibration sample_size must be greater than 0"
        );
        assert!(
            calibration.target_acceptance_probability.is_finite()
                && calibration.target_acceptance_probability > 0.0
                && calibration.target_acceptance_probability < 1.0,
            "simulated_annealing calibration target_acceptance_probability must be in (0, 1)"
        );
        assert_temperature(
            calibration.fallback_temperature,
            "simulated_annealing calibration fallback_temperature",
        );
    }
}

impl<S: PlanningSolution> Acceptor<S> for SimulatedAnnealingAcceptor<'_>
where
    S::Score: Score,
{
    fn enable_adaptive_history(&mut self) {
        self.adaptive = matches!(self.temperature_seed, TemperatureSeed::Calibrated(_));
    }

    fn search_window(&mut self, progress: bool) {
        if !self.adaptive {
            return;
        }
        for (level, (t, &ceiling)) in self
            .current_temperatures
            .iter_mut()
            .zip(&self.starting_temperatures)
            .enumerate()
        {
            // A plateau must not undo the cooling of a hard level the search has
            // satisfied. A hard level still violated needs the heat to escape.
            if ceiling <= self.hill_climbing_temperature
                || (!progress && self.satisfied_hard_levels[level])
            {
                continue;
            }
            *t = if progress {
                (*t * 0.875).max(self.hill_climbing_temperature)
            } else {
                (*t + ceiling / 8.0).min(ceiling)
            };
        }
    }

    #[inline(always)]
    fn is_accepted(
        &mut self,
        last_step_score: &S::Score,
        move_score: &S::Score,
        _move_signature: Option<&MoveTabuSignature>,
    ) -> bool {
        if *move_score >= *last_step_score {
            return true;
        }

        let Some((level, distance)) =
            worsening_distance_at_first_difference(last_step_score, move_score)
        else {
            return false;
        };

        if self.hard_regression_policy == HardRegressionPolicy::NeverAcceptHardRegression
            && S::Score::level_label(level) == ScoreLevel::Hard
        {
            return false;
        }

        if self.adaptive {
            if let Some(typical) = self
                .calibration_state
                .as_mut()
                .and_then(|state| state.typical(level, distance))
            {
                let old = self.starting_temperatures[level];
                let fraction = if old > 0.0 {
                    (self.current_temperatures[level] / old).min(1.0)
                } else {
                    1.0
                };
                self.starting_temperatures[level] = typical;
                self.current_temperatures[level] = typical * fraction;
            }
        } else if self.calibration_state.is_some() && !self.calibrate(level, distance) {
            return false;
        }

        let temperature = self.current_temperatures()[level];
        if temperature <= self.hill_climbing_temperature {
            return false;
        }

        let probability = (-(distance as f64) / temperature).exp();
        self.rng.random::<f64>() < probability
    }

    fn phase_started(&mut self, initial_score: &S::Score) {
        self.level_count = S::Score::levels_count();
        match self.temperature_seed {
            TemperatureSeed::PerLevel(temperatures) => {
                assert_simulated_annealing_parameters(
                    Some(temperatures),
                    self.level_count,
                    self.decay_rate,
                    self.hill_climbing_temperature,
                    None,
                );
                self.current_temperatures.clear();
            }
            TemperatureSeed::Calibrated(calibration) => {
                assert_simulated_annealing_parameters(
                    None,
                    self.level_count,
                    self.decay_rate,
                    self.hill_climbing_temperature,
                    Some(calibration),
                );
                self.current_temperatures.clear();
                self.current_temperatures.resize(self.level_count, 0.0);
                if self.adaptive {
                    self.starting_temperatures.clear();
                    self.starting_temperatures.resize(self.level_count, 0.0);
                    self.satisfied_hard_levels.clear();
                    self.satisfied_hard_levels.extend(
                        (0..self.level_count)
                            .map(|level| satisfies_hard_level(initial_score, level)),
                    );
                }
                // A restart forgets observations, not the storage reserved for them.
                let state = self
                    .calibration_state
                    .get_or_insert_with(|| CalibrationState {
                        config: calibration,
                        samples_by_level: Vec::with_capacity(self.level_count),
                        samples_seen: 0,
                    });
                state.samples_seen = 0;
                state
                    .samples_by_level
                    .resize_with(self.level_count, Vec::new);
                let capacity = if self.adaptive {
                    calibration.sample_size
                } else {
                    (calibration.sample_size / self.level_count.max(1)).max(1)
                };
                for samples in &mut state.samples_by_level {
                    samples.clear();
                    samples.reserve_exact(capacity);
                }
            }
        }
    }

    fn step_ended(
        &mut self,
        step_score: &S::Score,
        _accepted_move_signature: Option<MoveTabuSignature>,
    ) {
        if self.adaptive {
            for (level, satisfied) in self.satisfied_hard_levels.iter_mut().enumerate() {
                *satisfied |= satisfies_hard_level(step_score, level);
            }
        } else if self.calibration_state.is_some() {
            return;
        }
        let cool = |t: f64| (t * self.decay_rate).max(self.hill_climbing_temperature);
        if let Some(levels) = self.uncooled_seed() {
            self.current_temperatures
                .extend(levels.iter().map(|&t| cool(t)));
        } else {
            for temperature in &mut self.current_temperatures {
                *temperature = cool(*temperature);
            }
        }
    }
}

#[cfg(test)]
mod tests;
