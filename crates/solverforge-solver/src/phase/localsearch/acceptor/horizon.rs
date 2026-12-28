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
