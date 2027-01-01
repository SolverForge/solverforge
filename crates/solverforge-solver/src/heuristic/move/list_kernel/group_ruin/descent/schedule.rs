//! Coordinate-only descent scheduling shared by all list access types.
use super::{RuinUndo, SmallVec};

pub(super) struct Boundaries {
    pub(super) pending: SmallVec<[usize; 8]>,
    // A visited boundary may spend its quota on transfers before it reaches
    // segment exchanges. Remember its next (partner, width) until a gain.
    pub(super) compared: SmallVec<[Option<(usize, usize)>; 8]>,
}

impl Boundaries {
    pub(super) fn new(count: usize) -> Self {
        Self {
            pending: (0..count).rev().collect(),
            compared: smallvec::smallvec![None; count],
        }
    }

    #[inline(never)]
    pub(super) fn next(
        &mut self,
        rows: &RuinUndo,
        widen: bool,
        gained: bool,
    ) -> Option<(usize, usize)> {
        if widen && (self.pending.len() == rows.len() || gained) {
            // Process each repaired run from its head before a shorter suffix
            // can consume the trial budget.
            self.pending
                .sort_unstable_by_key(|&idx| std::cmp::Reverse((rows[idx].0, rows[idx].1)));
        }
        let i = self.pending.pop()?;
        if gained {
            self.compared.fill(None);
        }
        self.compared[i] = Some((0, 2));
        let partners = self.compared.iter().filter(|seen| seen.is_none()).count();
        Some((i, partners))
    }
}

// A strict gain invalidates comparisons on both affected routes.
#[inline(never)]
pub(super) fn revisit(
    pending: &mut SmallVec<[usize; 8]>,
    rows: &RuinUndo,
    owner: usize,
    target: usize,
) {
    for (idx, &(e, _, _)) in rows.iter().enumerate() {
        if (e == owner || e == target) && !pending.contains(&idx) {
            pending.push(idx);
        }
    }
}

/// Interleave gaps so a single long route cannot spend all trials.
/// Sweep all destinations before changing orientation at a gap.
pub(super) struct CrossGaps<'a> {
    targets: &'a [(usize, usize)],
    offsets: std::ops::RangeInclusive<usize>,
    both: bool,
    alternate: bool,
    reverse: bool,
    target: usize,
}

impl<'a> CrossGaps<'a> {
    pub(super) fn new(
        targets: &'a [(usize, usize)],
        longest: usize,
        gaps: usize,
        quota: usize,
        both: bool,
    ) -> Self {
        Self {
            targets,
            offsets: 0..=longest,
            both,
            alternate: gaps > quota / if both { 2 } else { 1 },
            reverse: false,
            target: 0,
        }
    }
}

impl Iterator for CrossGaps<'_> {
    type Item = (usize, usize, bool);

    #[inline(never)]
    fn next(&mut self) -> Option<Self::Item> {
        while !self.offsets.is_empty() {
            let offset = *self.offsets.start();
            while let Some(&(owner, length)) = self.targets.get(self.target) {
                self.target += 1;
                if offset > length {
                    continue;
                }
                let gap = if !self.alternate {
                    offset
                } else if offset.is_multiple_of(2) {
                    offset / 2
                } else {
                    length - offset / 2
                };
                return Some((owner, gap, self.reverse));
            }
            self.target = 0;
            self.reverse = self.both && !self.reverse;
            if !self.reverse {
                self.offsets.next();
            }
        }
        None
    }
}
