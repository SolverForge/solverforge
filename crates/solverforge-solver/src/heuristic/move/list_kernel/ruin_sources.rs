//! The positions a ruin move removes, grouped by entity.

use std::fmt;

use smallvec::SmallVec;

/// Positions to remove, grouped by entity: one flat position buffer and the
/// end offset of each entity's run in it. A move holds this by value, so the
/// layout stays flat instead of nesting one inline buffer per entity.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct RuinSources {
    /// `(entity, end offset in positions)` per source entity.
    entities: SmallVec<[(usize, usize); 4]>,
    positions: SmallVec<[usize; 8]>,
}

impl RuinSources {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// One entity's positions, taking the buffer as it is.
    pub(crate) fn single(entity: usize, indices: SmallVec<[usize; 8]>) -> Self {
        let mut entities = SmallVec::new();
        entities.push((entity, indices.len()));
        Self {
            entities,
            positions: indices,
        }
    }

    /// Appends one entity's positions as a new run.
    pub(crate) fn push(&mut self, entity: usize, indices: impl IntoIterator<Item = usize>) {
        self.positions.extend(indices);
        self.entities.push((entity, self.positions.len()));
    }

    /// The number of source entities.
    pub(crate) fn len(&self) -> usize {
        self.entities.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// The number of removed positions over every entity.
    pub(crate) fn position_count(&self) -> usize {
        self.positions.len()
    }

    /// Sort within each run without changing the order of the source owners.
    pub(crate) fn sort_positions(&mut self) {
        let mut start = 0;
        for &(_, end) in &self.entities {
            self.positions[start..end].sort_unstable();
            start = end;
        }
    }

    pub(crate) fn iter(&self) -> Iter<'_> {
        Iter {
            sources: self,
            entity: 0,
        }
    }

    /// One run per entity, entities ascending, positions sorted and
    /// distinct, empty runs dropped. A single run is sorted in place and
    /// already canonical sources are returned unchanged.
    pub(crate) fn canonical(mut self) -> Self {
        if self.entities.len() == 1 {
            self.positions.sort_unstable();
            self.positions.dedup();
            if self.positions.is_empty() {
                self.entities.clear();
            } else {
                self.entities[0].1 = self.positions.len();
            }
            return self;
        }
        if self.is_canonical() {
            return self;
        }
        let mut pairs: SmallVec<[(usize, usize); 8]> = self
            .iter()
            .flat_map(|(entity, indices)| indices.iter().map(move |&index| (entity, index)))
            .collect();
        pairs.sort_unstable();
        pairs.dedup();
        let mut merged = Self::new();
        let mut run = 0;
        while run < pairs.len() {
            let entity = pairs[run].0;
            let end = run + pairs[run..].partition_point(|&(other, _)| other == entity);
            merged.push(entity, pairs[run..end].iter().map(|&(_, index)| index));
            run = end;
        }
        merged
    }

    fn is_canonical(&self) -> bool {
        self.entities.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && self.iter().all(|(_, indices)| {
                !indices.is_empty() && indices.windows(2).all(|pair| pair[0] < pair[1])
            })
    }

    /// The same runs ordered by entity, each run kept as it is.
    pub(crate) fn sorted_by_entity(self) -> Self {
        if self.entities.windows(2).all(|pair| pair[0].0 <= pair[1].0) {
            return self;
        }
        let mut order: SmallVec<[usize; 4]> = (0..self.entities.len()).collect();
        order.sort_by_key(|&run| self.entities[run].0);
        let mut sorted = Self::new();
        for run in order {
            let start = if run == 0 {
                0
            } else {
                self.entities[run - 1].1
            };
            let (entity, end) = self.entities[run];
            sorted.push(entity, self.positions[start..end].iter().copied());
        }
        sorted
    }
}

impl<I: IntoIterator<Item = usize>> FromIterator<(usize, I)> for RuinSources {
    fn from_iter<T: IntoIterator<Item = (usize, I)>>(iter: T) -> Self {
        let mut sources = Self::new();
        for (entity, indices) in iter {
            sources.push(entity, indices);
        }
        sources
    }
}

/// Iterates `(entity, positions)` runs in stored order.
pub(crate) struct Iter<'a> {
    sources: &'a RuinSources,
    entity: usize,
}

impl<'a> Iterator for Iter<'a> {
    type Item = (usize, &'a [usize]);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let &(entity, end) = self.sources.entities.get(self.entity)?;
        let start = if self.entity == 0 {
            0
        } else {
            self.sources.entities[self.entity - 1].1
        };
        self.entity += 1;
        Some((entity, &self.sources.positions[start..end]))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.sources.entities.len() - self.entity;
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for Iter<'_> {}

impl<'a> IntoIterator for &'a RuinSources {
    type Item = (usize, &'a [usize]);
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for RuinSources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}
