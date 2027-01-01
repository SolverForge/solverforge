//! One reversible trial and a bounded checkpoint for the annealing walk.
use super::{Row, Rows, SmallVec, FANOUT, SIZE, WIDTH};

// A visit or route head has only one outgoing edge. Remember its first
// overwritten successor since the best cost, even across rejected trials.
// A new best discards the entire history in constant space.
pub(super) struct Checkpoint {
    next: [u8; SIZE + WIDTH],
}

const END: u8 = SIZE as u8;
const UNCHANGED: u8 = u8::MAX;

impl Checkpoint {
    pub(super) fn new() -> Self {
        Self {
            next: [UNCHANGED; SIZE + WIDTH],
        }
    }

    fn remember(&mut self, owner: usize, row: &Row, gap: usize, skip: usize) {
        let from = if gap == 0 {
            SIZE + owner
        } else {
            row[gap - 1] as usize
        };
        if self.next[from] == UNCHANGED {
            self.next[from] = row.get(gap + skip).copied().unwrap_or(END);
        }
    }

    pub(super) fn restore(mut self, rows: &mut Rows) {
        for (i, row) in rows.iter().enumerate() {
            for gap in 0..=row.len() {
                self.remember(i, row, gap, 0);
            }
        }
        for (i, row) in rows.iter_mut().enumerate() {
            row.clear();
            let mut id = self.next[SIZE + i];
            while id != END {
                row.push(id);
                id = self.next[id as usize];
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Trial {
    // Shuffle indices, not the cut strings needed to undo a partial repair.
    pub(super) removed: Row,
    cuts: SmallVec<[(u8, u8, u8); FANOUT]>,
    inserted: SmallVec<[(u8, u8); SIZE]>,
}

impl Trial {
    pub(super) fn cut(
        &mut self,
        best: &mut Checkpoint,
        i: usize,
        row: &mut Row,
        start: usize,
        size: usize,
    ) {
        for gap in start..=start + size {
            best.remember(i, row, gap, 0);
        }
        self.cuts
            .push((i as u8, start as u8, self.removed.len() as u8));
        self.removed.extend(row.drain(start..start + size));
    }

    pub(super) fn inserted(&mut self, best: &mut Checkpoint, i: u8, pos: u8, row: &Row) {
        // The successful insertion replaced the edge over this gap. The
        // inserted visit's own outgoing edge was recorded at removal.
        best.remember(i as usize, row, pos as usize, 1);
        self.inserted.push((i, pos));
    }

    pub(super) fn rollback(&mut self, rows: &mut Rows) {
        while let Some((i, pos)) = self.inserted.pop() {
            rows[i as usize].remove(pos as usize);
        }
        while let Some((i, start, offset)) = self.cuts.pop() {
            // Undo cuts last-first, keeping each drained run in source order.
            rows[i as usize].insert_many(start as usize, self.removed.drain(offset as usize..));
        }
    }
}
