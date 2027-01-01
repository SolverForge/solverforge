//! Resumable joint placements in declared member order.

use super::{ordered_index, GroupSnapshot, JointPositions, MoveStreamContext, Observe, MIX};

// A stop must leave the next operation pending, including inside the salt
// fold: restarting a long prefix can starve a repeatedly interrupted cursor.
#[derive(Debug)]
enum Stage {
    Staying(usize),
    Advance,
    Identity { index: usize, base: usize },
    Emit(JointPositions),
}

#[derive(Debug)]
pub(super) struct PlacementStream {
    member_count: usize,
    list_len: usize,
    max_gap: usize,
    salt: u64,
    // Canonical gaps are their own offsets. Only seeded orders need both.
    pub(super) offsets: JointPositions,
    pub(super) values: JointPositions,
    used: usize,
    backtracking: bool,
    offset: usize,
    hashed: usize,
    prefix: u64,
    stage: Stage,
}

fn tick(left: &mut usize, work: &mut impl Observe) -> Option<()> {
    if *left == 0 {
        if work.stopped() {
            return None;
        }
        *left = 64;
    }
    *left -= 1;
    Some(())
}

impl PlacementStream {
    pub(super) fn new(
        member_count: usize,
        list_len: usize,
        max_gap: Option<usize>,
        salt: u64,
    ) -> Self {
        Self {
            member_count,
            list_len,
            max_gap: max_gap.unwrap_or(usize::MAX),
            salt,
            offsets: JointPositions::new(),
            values: JointPositions::with_capacity(member_count),
            used: 0,
            backtracking: false,
            offset: 0,
            hashed: 0,
            prefix: salt,
            stage: Stage::Staying(0),
        }
    }

    fn range(&self) -> usize {
        if self.values.is_empty() {
            return self.list_len + 1;
        }
        self.max_gap.min(self.list_len - self.used) + 1
    }

    // Pop exhausted levels, then extend the surviving prefix one gap at a
    // time. `used` is always the sum of the committed prefix, even on stop.
    fn advance(
        &mut self,
        context: MoveStreamContext,
        left: &mut usize,
        work: &mut impl Observe,
    ) -> Option<bool> {
        if self.member_count == 0 {
            return Some(false);
        }
        while self.backtracking {
            tick(left, work)?;
            let Some(value) = self.values.pop() else {
                return Some(false);
            };
            self.used -= value;
            let offset = self.offsets.pop().unwrap_or(value) + 1;
            if offset < self.range() {
                self.offset = offset;
                self.backtracking = false;
            }
        }
        while self.values.len() < self.member_count {
            tick(left, work)?;
            let value = if context.is_canonical() {
                self.offset
            } else {
                if self.hashed == 0 {
                    self.prefix = self.salt ^ self.values.len() as u64;
                }
                while self.hashed < self.values.len() {
                    tick(left, work)?;
                    self.prefix = (self.prefix ^ self.values[self.hashed] as u64).wrapping_mul(MIX);
                    self.hashed += 1;
                }
                self.hashed = 0;
                self.offsets.push(self.offset);
                ordered_index(self.offset, self.range(), context, self.prefix)
            };
            self.values.push(value);
            self.used += value;
            self.offset = 0;
        }
        self.backtracking = true;
        Some(true)
    }

    pub(super) fn next(
        &mut self,
        snapshot: &GroupSnapshot,
        destination: usize,
        context: MoveStreamContext,
        collect: bool,
        work: &mut impl Observe,
    ) -> Option<Option<JointPositions>> {
        let mut left = 64;
        if let Stage::Staying(index) = &mut self.stage {
            if *index != 0 && work.stopped() {
                return None;
            }
            while *index < self.member_count {
                tick(&mut left, work)?;
                self.list_len -= usize::from(snapshot.members[*index].0 == destination);
                *index += 1;
            }
            if !context.is_canonical() {
                self.offsets.reserve(self.member_count);
            }
            self.stage = Stage::Advance;
        }
        loop {
            if work.stopped() {
                return None;
            }
            left = 64;
            if matches!(self.stage, Stage::Advance) {
                if !self.advance(context, &mut left, work)? {
                    return Some(None);
                }
                if let Some(cost) = work.meter() {
                    cost.probes += 1;
                }
                self.stage = Stage::Identity { index: 0, base: 0 };
            }
            if let Stage::Identity { index, base } = &mut self.stage {
                while *index < self.member_count {
                    tick(&mut left, work)?;
                    let target = *base + self.values[*index];
                    if snapshot.members[*index] != (destination, target) {
                        break;
                    }
                    *base = target + 1;
                    *index += 1;
                }
                if *index == self.member_count {
                    self.stage = Stage::Advance;
                    continue;
                }
                if !collect {
                    self.stage = Stage::Advance;
                    return Some(Some(JointPositions::new()));
                }
                self.stage = Stage::Emit(JointPositions::with_capacity(self.member_count));
            }
            let Stage::Emit(positions) = &mut self.stage else {
                unreachable!()
            };
            let mut base = positions.last().map_or(0, |p| p + 1);
            while positions.len() < self.member_count {
                tick(&mut left, work)?;
                let target = base + self.values[positions.len()];
                positions.push(target);
                base = target + 1;
            }
            let result = std::mem::take(positions);
            self.stage = Stage::Advance;
            return Some(Some(result));
        }
    }
}
