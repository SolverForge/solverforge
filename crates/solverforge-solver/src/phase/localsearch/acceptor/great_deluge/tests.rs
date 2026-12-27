use super::*;
use solverforge_core::score::SoftScore;

#[derive(Clone)]
struct TestSolution {
    score: Option<SoftScore>,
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
fn test_accepts_improving_moves() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new(0.001);
    acceptor.phase_started(&SoftScore::of(-100));

    assert!(acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-50), None));
}

#[test]
fn test_accepts_above_water_level() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new(0.001);
    acceptor.phase_started(&SoftScore::of(-100));

    assert!(acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-100), None));
    assert!(acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-90), None));
}

#[test]
fn test_rejects_below_water_level() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new(0.001);
    acceptor.phase_started(&SoftScore::of(-100));

    assert!(!acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-110), None));
}

#[test]
fn test_water_rises_over_time() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new(0.1);
    acceptor.phase_started(&SoftScore::of(-100));

    assert!(acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-100), None));
    assert!(!acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-101), None));

    acceptor.step_ended(&SoftScore::of(-100), None);
    assert!(acceptor.is_accepted(&SoftScore::of(-90), &SoftScore::of(-90), None));
    assert!(!acceptor.is_accepted(&SoftScore::of(-90), &SoftScore::of(-91), None));

    acceptor.step_ended(&SoftScore::of(-90), None);
    assert!(acceptor.is_accepted(&SoftScore::of(-80), &SoftScore::of(-80), None));
    assert!(!acceptor.is_accepted(&SoftScore::of(-80), &SoftScore::of(-81), None));
}

#[test]
fn test_phase_reset() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new(0.1);
    acceptor.phase_started(&SoftScore::of(-100));
    acceptor.step_ended(&SoftScore::of(-100), None);
    acceptor.phase_ended();

    acceptor.phase_started(&SoftScore::of(-50));
    assert!(acceptor.is_accepted(&SoftScore::of(-50), &SoftScore::of(-50), None));
    assert!(!acceptor.is_accepted(&SoftScore::of(-50), &SoftScore::of(-51), None));
}

#[test]
fn default_rain_accumulates_across_steps_and_resets_between_phases() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::default();
    let initial = SoftScore::of(-100);
    acceptor.phase_started(&initial);
    for _ in 0..10 {
        acceptor.step_ended(&initial, None);
    }

    let threshold = SoftScore::of(-99);
    assert!(!acceptor.is_accepted(&threshold, &initial, None));
    assert!(acceptor.is_accepted(&threshold, &threshold, None));

    acceptor.phase_ended();
    acceptor.phase_started(&initial);
    acceptor.step_ended(&initial, None);
    assert!(acceptor.is_accepted(&threshold, &initial, None));
}

#[test]
fn rounds_the_total_rise_instead_of_each_step() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new(0.125);
    let initial = SoftScore::of(-12);
    acceptor.phase_started(&initial);
    for _ in 0..2 {
        acceptor.step_ended(&initial, None);
    }

    // Two rises of 1.5 give a total rise of 3, not 4.
    let threshold = SoftScore::of(-9);
    assert!(acceptor.is_accepted(&threshold, &threshold, None));
    assert!(!acceptor.is_accepted(&threshold, &SoftScore::of(-10), None));
}

#[test]
fn water_can_cross_zero_even_when_the_total_rise_exceeds_i64() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new(0.75);
    let initial = SoftScore::of(-(3_i64 << 61));
    acceptor.phase_started(&initial);
    for _ in 0..2 {
        acceptor.step_ended(&initial, None);
    }

    let threshold = SoftScore::of(3_i64 << 60);
    assert!(acceptor.is_accepted(&threshold, &threshold, None));
    assert!(!acceptor.is_accepted(&threshold, &SoftScore::of((3_i64 << 60) - 1), None));
}

#[test]
fn large_integral_rain_preserves_the_initial_offset() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::new((1_u64 << 54) as f64);
    let initial = SoftScore::of(-1);
    acceptor.phase_started(&initial);
    acceptor.step_ended(&initial, None);

    let threshold = SoftScore::of((1_i64 << 54) - 1);
    assert!(acceptor.is_accepted(&threshold, &threshold, None));
    assert!(!acceptor.is_accepted(&threshold, &SoftScore::of((1_i64 << 54) - 2), None));
}

#[test]
fn default_rain_rounds_the_accumulated_rise_only_once() {
    let mut acceptor = GreatDelugeAcceptor::<TestSolution>::default();
    let initial = SoftScore::of(-100);
    acceptor.phase_started(&initial);
    for step in 1..=1000 {
        acceptor.step_ended(&initial, None);
        // The default rate gives one point every ten steps. At step 15
        // rounding the ratio first would put the rise just below 1.5.
        let expected = -100 + (step + 5) / 10;
        assert_eq!(
            acceptor.water_level,
            Some(SoftScore::of(expected)),
            "step {step}"
        );
    }
}

#[test]
fn a_wide_product_keeps_its_low_bits_at_the_rounding_boundary() {
    let steps = 1_u64 << 60;
    let rate = 2.0_f64.powi(-123);
    let start = -(1_i64 << 62);
    assert_eq!(water_level(start, steps - 1, rate), start);
    assert_eq!(water_level(start, steps, rate), start + 1);
}

#[test]
#[should_panic(expected = "Great Deluge water level overflow")]
fn a_water_level_outside_i64_does_not_wrap() {
    water_level(i64::MAX, 1, 1.0);
}
