use super::*;

// A source transfers to the runtime carrier on its first pull. Pending draws
// count as live, so releasing that first occurrence cannot erase a later one.
pub(super) struct Samples<'p, S> {
    pub(super) moves: Vec<Option<RuntimeCompoundMove<'p, S>>>,
    occurrences: Vec<Option<CandidateId>>,
    remaining: Vec<usize>,
}
impl<'p, S> Samples<'p, S> {
    pub(super) fn new() -> Self {
        Self {
            moves: Vec::new(),
            occurrences: Vec::new(),
            remaining: Vec::new(),
        }
    }
    pub(super) fn len(&self) -> usize {
        self.occurrences.len()
    }
    pub(super) fn push(&mut self, mov: RuntimeCompoundMove<'p, S>) {
        self.occurrences
            .push(Some(CandidateId::new(self.moves.len())));
        self.moves.push(Some(mov));
        self.remaining.push(1);
    }
    pub(super) fn repeat(&mut self, id: CandidateId) {
        let source = self.source(id).expect("prepared sample");
        self.remaining[source.index()] += 1;
        self.occurrences.push(Some(source));
    }
    pub(super) fn source(&self, id: CandidateId) -> Option<CandidateId> {
        *self.occurrences.get(id.index())?
    }
    // Selection is terminal for this source, including yet-to-be-pulled aliases.
    pub(super) fn select(&mut self, source: CandidateId) {
        if self.remaining[source.index()] != 0 {
            for id in &mut self.occurrences {
                if *id == Some(source) {
                    *id = None;
                }
            }
            self.remaining[source.index()] = 0;
        }
    }
    pub(super) fn release(&mut self, id: CandidateId) -> Option<(CandidateId, bool)> {
        let source = self.occurrences.get_mut(id.index())?.take()?;
        let remaining = &mut self.remaining[source.index()];
        *remaining -= 1;
        if *remaining == 0 {
            self.moves[source.index()] = None;
        }
        Some((source, *remaining == 0))
    }
}
