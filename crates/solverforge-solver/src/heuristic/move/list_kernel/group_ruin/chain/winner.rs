use super::RuinUndo;

// The winning prefix stays on the active path. Each winning link moves
// into the reversed suffix only when its own branch unwinds.
#[derive(Default)]
pub(super) struct Winner {
    pub(super) shared: usize,
    pub(super) suffix: RuinUndo,
}

impl Winner {
    pub(super) fn select(&mut self, len: usize) {
        self.shared = len;
        self.suffix.clear();
    }

    pub(super) fn unwind(&mut self, len: usize, entry: (usize, usize, usize)) {
        if len < self.shared {
            self.shared = len;
            self.suffix.push(entry);
        }
    }

    pub(super) fn prefers(&self, candidate: &RuinUndo, source: usize) -> bool {
        // Every member of the terminal unit has the same owner.
        let closes = candidate.last().unwrap().0 == source;
        let incumbent_closes = self.suffix[0].0 == source;
        (!closes && incumbent_closes)
            || (closes == incumbent_closes
                && candidate[self.shared..].iter().lt(self.suffix.iter().rev()))
    }
}
