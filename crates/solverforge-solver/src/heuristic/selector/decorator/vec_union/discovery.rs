use super::CandidateId;

// No child ordinal can equal the length of the address space.
const RETIRED: usize = usize::MAX;

#[derive(Default)]
pub(crate) struct UnionDiscovery {
    // Dense IDs from child zero need no mapping. The child owns their liveness.
    identity_prefix: usize,
    pub(super) issued: usize,
    pub(super) suffix: Vec<(usize, CandidateId)>,
    // Only survivors of a compaction need explicit keys. Newly issued IDs
    // always form a dense tail, including when every earlier ID has retired.
    survivors: Vec<usize>,
    retired: usize,
}

impl UnionDiscovery {
    pub(crate) fn push(&mut self, lane: usize, child: CandidateId) -> CandidateId {
        let id = CandidateId::new(self.issued);
        if lane == 0 && self.issued == self.identity_prefix && child == id {
            self.identity_prefix += 1;
        } else {
            if self.suffix.len() == self.suffix.capacity()
                && self.retired != 0
                && self.retired >= self.suffix.len() / 2
            {
                self.compact();
            }
            self.suffix.push((lane, child));
        }
        self.issued += 1;
        id
    }

    fn tail_start(&self) -> usize {
        self.issued - (self.suffix.len() - self.survivors.len())
    }

    fn position(&self, id: usize) -> Option<usize> {
        if id >= self.issued {
            return None;
        }
        if id >= self.tail_start() {
            Some(self.suffix.len() - (self.issued - id))
        } else {
            self.survivors.binary_search(&id).ok()
        }
    }

    pub(crate) fn resolve(&self, id: CandidateId) -> Option<(usize, CandidateId)> {
        if id.index() < self.identity_prefix {
            return Some((0, id));
        }
        let entry = self.suffix[self.position(id.index())?];
        (entry.0 != RETIRED).then_some(entry)
    }

    pub(crate) fn remove(&mut self, id: CandidateId) -> Option<(usize, CandidateId)> {
        if id.index() < self.identity_prefix {
            return Some((0, id));
        }
        let pos = self.position(id.index())?;
        let entry = self.suffix[pos];
        if entry.0 == RETIRED {
            return None;
        }
        self.suffix[pos].0 = RETIRED;
        self.retired += 1;
        Some(entry)
    }

    fn compact(&mut self) {
        let start = self.tail_start();
        let old = self.survivors.len();
        let mut live = 0;
        for i in 0..self.suffix.len() {
            if self.suffix[i].0 == RETIRED {
                continue;
            }
            let id = if i < old {
                self.survivors[i]
            } else {
                start + (i - old)
            };
            if live < old {
                self.survivors[live] = id;
            } else {
                self.survivors.push(id);
            }
            self.suffix[live] = self.suffix[i];
            live += 1;
        }
        self.survivors.truncate(live);
        self.suffix.truncate(live);
        self.retired = 0;
    }
}
