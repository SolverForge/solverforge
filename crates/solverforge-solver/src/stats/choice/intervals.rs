//! Only consumed interval trials advance the next opening of their assignment group.
use super::Ledger;

impl Ledger {
    pub(crate) fn interval_rank(&self) -> usize {
        let base = self.groups[self.node][self.leaf].expect("assignment family layout");
        let (id, _) = self.family_edge[self.offsets[self.node] + base].unwrap();
        self.interval_ranks[id].next
    }

    pub(crate) fn mark_interval(&mut self, family: usize) {
        let base = self.groups[self.node][self.leaf].expect("assignment family layout");
        self.pending[self.slot * self.width + self.offsets[self.node] + base + family].interval =
            true;
    }
}

impl super::IntervalRank {
    pub(super) fn advance(&mut self) {
        if !self.advanced {
            self.next = self.next.wrapping_add(1);
            self.advanced = true;
        }
    }
}
