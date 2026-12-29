//! Great Deluge acceptor.

use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;

use super::Acceptor;
use crate::heuristic::r#move::MoveTabuSignature;

/// Great Deluge acceptor - accepts moves above a rising water level.
///
/// The water level starts at the initial solution's score and rises over time.
/// A move is accepted if its resulting score is at or above the current water level.
/// This allows temporary score degradation while gradually tightening acceptance.
///
/// # Algorithm
///
/// 1. Water level starts at initial score
/// 2. After `n` steps, add `round(n * rain_speed * |initial_score|)` to the initial score
/// 3. Accept if `move_score >= water_level`
///
pub(crate) struct GreatDelugeAcceptor<S: PlanningSolution> {
    // Rain speed - ratio of |initial_score| to add per step.
    rain_speed: f64,
    // Current water level.
    water_level: Option<S::Score>,
    initial_score: Option<S::Score>,
    completed_steps: u64,
    // Reuse the level buffer for the whole phase.
    levels: Vec<i64>,
}

impl<S: PlanningSolution> Debug for GreatDelugeAcceptor<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GreatDelugeAcceptor")
            .field("rain_speed", &self.rain_speed)
            .finish()
    }
}

impl<S: PlanningSolution> Clone for GreatDelugeAcceptor<S> {
    fn clone(&self) -> Self {
        Self {
            rain_speed: self.rain_speed,
            water_level: self.water_level,
            initial_score: self.initial_score,
            completed_steps: self.completed_steps,
            levels: vec![0; S::Score::levels_count()],
        }
    }
}

impl<S: PlanningSolution> GreatDelugeAcceptor<S> {
    /// Creates a new Great Deluge acceptor.
    ///
    /// # Arguments
    /// * `rain_speed` - Ratio of |initial_score| to raise water level per step.
    ///   Typical values: 0.0001 to 0.01
    pub(crate) fn new(rain_speed: f64) -> Self {
        Self {
            rain_speed,
            water_level: None,
            initial_score: None,
            completed_steps: 0,
            levels: vec![0; S::Score::levels_count()],
        }
    }
}

impl<S: PlanningSolution> Default for GreatDelugeAcceptor<S> {
    fn default() -> Self {
        Self::new(0.001)
    }
}

impl<S: PlanningSolution> Acceptor<S> for GreatDelugeAcceptor<S> {
    fn is_accepted(
        &mut self,
        last_step_score: &S::Score,
        move_score: &S::Score,
        _move_signature: Option<&MoveTabuSignature>,
    ) -> bool {
        // Always accept improving moves
        if move_score > last_step_score {
            return true;
        }

        // Accept if at or above water level
        match &self.water_level {
            Some(water_level) => move_score >= water_level,
            None => true, // No water level yet, accept
        }
    }

    fn phase_started(&mut self, initial_score: &S::Score) {
        self.water_level = Some(*initial_score);
        self.initial_score = Some(*initial_score);
        self.completed_steps = 0;
    }

    fn step_ended(
        &mut self,
        _step_score: &S::Score,
        _accepted_move_signature: Option<MoveTabuSignature>,
    ) {
        let Some(initial) = self.initial_score else {
            return;
        };
        self.completed_steps += 1;
        for (index, level) in self.levels.iter_mut().enumerate() {
            *level = water_level(
                initial.level_number(index),
                self.completed_steps,
                self.rain_speed,
            );
        }
        self.water_level = Some(S::Score::from_level_numbers(&self.levels));
    }

    fn phase_ended(&mut self) {
        self.water_level = None;
        self.initial_score = None;
    }
}

// Count half-points before rounding. Multiplying the rate by the step
// count in f64 first can move the exact product across a rounding boundary.
fn water_level(initial: i64, steps: u64, rate: f64) -> i64 {
    let units = u128::from(initial.unsigned_abs()) * u128::from(steps);
    let bits = rate.to_bits();
    let exponent = (bits >> 52) as u32;
    let rise = if exponent >= 1023 + 52 {
        // The rate is integral. A product beyond u128 cannot fit the final level.
        units.saturating_mul(rate as u128)
    } else {
        let significand = u128::from((bits & ((1 << 52) - 1)) | (1 << 52));
        // The binary exponent is biased by 1023, with 52 fraction bits.
        // Keep one extra bit to round ties up. Subnormals shift out entirely.
        let shift = 1023 + 51 - exponent;
        let halves = if shift < 64 {
            // Overflow here leaves at least 65 bits after rounding.
            units
                .checked_mul(significand)
                .expect("Great Deluge rise overflow")
                >> shift
        } else {
            // Only bits above the low 64 can reach the result. The upper
            // part, including the carry, fits in 128 bits.
            let carry = (u128::from(units as u64) * significand) >> 64;
            let high = (units >> 64) * significand + carry;
            high.checked_shr(shift - 64).unwrap_or(0)
        };
        halves.div_ceil(2)
    };

    // A rise larger than i64::MAX can still fit when starting below zero.
    let rise = u64::try_from(rise).expect("Great Deluge rise overflow");
    initial
        .checked_add_unsigned(rise)
        .expect("Great Deluge water level overflow")
}

#[cfg(test)]
mod tests;
