//! The search owns progress windows. Only actual acceptor calls contribute
//! observations; speculative trials never advance this clock.
#[derive(Clone, Copy, Default)]
pub(super) struct Horizon {
    calls: u64,
    accepted: u64,
    neutral: u64,
}

impl Horizon {
    pub(super) fn start<T: Copy>(&mut self, ring: &mut Vec<T>, nominal: usize, initial: T) {
        *self = Self::default();
        ring.clear();
        ring.reserve_exact(nominal * 2);
        ring.resize(nominal, initial);
    }

    pub(super) fn observe(&mut self, accepted: bool, neutral: bool) {
        self.calls = self.calls.saturating_add(1);
        self.accepted = self.accepted.saturating_add(u64::from(accepted));
        self.neutral = self.neutral.saturating_add(u64::from(accepted && neutral));
    }

    pub(super) fn target(&mut self, progress: bool, nominal: usize, len: usize) -> usize {
        let sample = std::mem::take(self);
        let step = nominal.div_ceil(4);
        if progress {
            if len < nominal {
                (len + step).min(nominal)
            } else {
                len.saturating_sub(step).max(nominal)
            }
        } else if sample.calls == 0 {
            len
        } else if sample.accepted <= sample.calls / 4 {
            (len + step).min(nominal * 2)
        } else if sample.neutral >= sample.calls - sample.calls / 4 {
            len.saturating_sub(step).max(nominal.div_ceil(2))
        } else {
            len
        }
    }

    pub(super) fn finish<T: Copy>(
        &mut self,
        progress: bool,
        nominal: usize,
        ring: &mut Vec<T>,
        oldest: &mut usize,
    ) -> bool {
        let len = ring.len();
        let target = self.target(progress, nominal, len);
        if target == len {
            return false;
        }
        // Linearize oldest first. Drop only the oldest values on shrink;
        // extend the oldest live observation backwards when widening.
        ring.rotate_left(*oldest);
        if target < len {
            ring.copy_within(len - target.., 0);
            ring.truncate(target);
        } else {
            ring.resize(target, ring[0]);
            ring.rotate_right(target - len);
        }
        *oldest = 0;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn consecutive_progress_windows_override_pressure_until_history_matches_frozen() {
        use crate::phase::localsearch::{
            Acceptor, DiversifiedLateAcceptanceAcceptor, LateAcceptanceAcceptor,
        };
        use crate::test_utils::TestSolution;
        use solverforge_core::score::SoftScore;

        fn check(
            mut a: impl Acceptor<TestSolution>,
            adaptive: bool,
            neutral: bool,
            gains: i64,
            strict: i64,
        ) {
            if adaptive {
                a.enable_adaptive_history();
            }
            let score = SoftScore::of;
            let mut current = 0;
            a.phase_started(&score(current));
            for window in 0..2 + gains {
                let progress = window >= 2;
                for _ in 0..2 {
                    let trial = if neutral { current } else { -1 };
                    for _ in 0..3 {
                        assert_eq!(a.is_accepted(&score(current), &score(trial), None), neutral);
                    }
                    if progress {
                        assert!(a.is_accepted(&score(current), &score(current + 1), None));
                        current += 1;
                    }
                    a.step_ended(&score(current), None);
                }
                // Even with two gains, the sample still meets the 75% neutral
                // or 25% accepted cutoff. Progress must win exactly once.
                a.search_window(progress);
            }

            // Fill every live slot before the next window closes. Both clocks
            // now see the same staircase; only diversified acceptance is strict.
            for _ in 0..12 {
                assert!(a.is_accepted(&score(current), &score(current + 1), None));
                current += 1;
                a.step_ended(&score(current), None);
            }
            let lag = match (adaptive, neutral) {
                (false, _) => 8,
                (true, true) => 4 + 2 * gains,
                (true, false) => 12 - 2 * gains,
            };
            let first = current - lag + 1 + strict;
            assert!(!a.is_accepted(&score(current), &score(first - 1), None));
            assert!(a.is_accepted(&score(current), &score(first), None));
        }

        for adaptive in [false, true] {
            for neutral in [false, true] {
                for gains in 0..=2 {
                    check(LateAcceptanceAcceptor::new(8), adaptive, neutral, gains, 0);
                    check(
                        DiversifiedLateAcceptanceAcceptor::new(8),
                        adaptive,
                        neutral,
                        gains,
                        1,
                    );
                }
            }
        }
    }

    #[test]
    fn hard_reanchor_between_shrink_and_growth_discards_only_prior_pressure() {
        use crate::phase::localsearch::{
            Acceptor, DiversifiedLateAcceptanceAcceptor, LateAcceptanceAcceptor,
        };
        use solverforge_core::domain::PlanningSolution;
        use solverforge_core::score::HardSoftScore;

        #[derive(Clone)]
        struct Plan;
        impl PlanningSolution for Plan {
            type Score = HardSoftScore;
            fn score(&self) -> Option<Self::Score> {
                None
            }
            fn set_score(&mut self, _: Option<Self::Score>) {}
        }

        fn check(mut a: impl Acceptor<Plan>, windows: usize, first: i64) {
            let score = HardSoftScore::of;
            let mut current = score(-1, 0);
            a.enable_adaptive_history();
            a.phase_started(&current);
            for _ in 0..2 {
                for _ in 0..3 {
                    assert!(a.is_accepted(&current, &current, None));
                }
                assert!(!a.is_accepted(&current, &score(-2, 0), None));
                a.step_ended(&current, None);
                a.search_window(false);
            }
            if windows > 0 {
                let winner = score(0, 0);
                assert!(a.is_accepted(&current, &winner, None));
                a.step_ended(&winner, None);
                current = winner;
                // Exactly 25% accepted; counting the hard winner would prevent growth.
                for _ in 0..3 {
                    assert!(!a.is_accepted(&current, &score(0, -1), None));
                }
                assert!(a.is_accepted(&current, &current, None));
                a.step_ended(&current, None);
                a.search_window(false);
            }
            for soft in 1..=12 {
                let next = score(current.hard(), soft);
                assert!(a.is_accepted(&current, &next, None));
                a.step_ended(&next, None);
                current = next;
                if windows == 2 && soft == 1 {
                    a.search_window(true);
                }
            }
            assert!(!a.is_accepted(&current, &score(current.hard(), first - 1), None));
            assert!(a.is_accepted(&current, &score(current.hard(), first), None));
        }

        // First admissible soft score after 12 gains: plain resets its lag to
        // nominal on commit; diversified refills its live ring and is strict.
        for (windows, plain, diversified) in [(0, 9, 10), (1, 3, 8), (2, 5, 6)] {
            check(LateAcceptanceAcceptor::new(8), windows, plain);
            check(
                DiversifiedLateAcceptanceAcceptor::new(8),
                windows,
                diversified,
            );
        }
    }

    #[test]
    fn ring_wrap_resize_matches_oracle() {
        for n in 1usize..=17 {
            let mut h = Horizon::default();
            let mut ring = Vec::new();
            h.start(&mut ring, n, 0);
            let allocation = ring.as_ptr();
            let mut cursor = 0;
            let mut q = VecDeque::from(vec![0; n]);
            for i in 1..=512 {
                ring[cursor] = i;
                cursor = (cursor + 1) % ring.len();
                q.pop_front();
                q.push_back(i);
                let mode = ((i - 1) / 9) % 3;
                h.observe(mode != 0, mode == 1);
                if i % 3 == 0 {
                    let size = q.len();
                    let step = n.div_ceil(4);
                    let target = match mode {
                        0 => (size + step).min(2 * n),
                        1 => size.saturating_sub(step).max(n.div_ceil(2)),
                        _ if size > n => size.saturating_sub(step).max(n),
                        _ => (size + step).min(n),
                    };
                    h.finish(mode == 2, n, &mut ring, &mut cursor);
                    while q.len() > target {
                        q.pop_front();
                    }
                    while q.len() < target {
                        q.push_front(q[0]);
                    }
                }
                assert_eq!(allocation, ring.as_ptr());
                assert!(ring[cursor..].iter().chain(&ring[..cursor]).eq(q.iter()));
            }
        }
    }
}
