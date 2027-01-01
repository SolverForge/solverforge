use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use super::pillar::{Pillar, SubPillarConfig};
use super::snapshots::{SnapshotTable, SnapshotWriter};

/// One run covers every start position for a given pillar and width.
struct WindowRun {
    pillar: usize,
    width: usize,
    end: usize,
}

/// Window runs stay local; shared swaps decode widths relative to the minimum.
#[derive(Debug)]
pub(crate) struct PillarRows<V> {
    pillars: Vec<Pillar<V>>,
    minimum: usize,
}

#[cfg(test)]
impl PillarRows<usize> {
    pub(super) fn pair(left: Vec<usize>, right: Vec<usize>) -> Self {
        Self {
            pillars: vec![
                Pillar {
                    shared_value: 0,
                    rows: left,
                },
                Pillar {
                    shared_value: 1,
                    rows: right,
                },
            ],
            minimum: 0,
        }
    }
}

impl<V> Default for PillarRows<V> {
    fn default() -> Self {
        Self {
            pillars: Vec::new(),
            minimum: 0,
        }
    }
}

pub(super) struct PillarGroups<'a, V> {
    pillars: SnapshotTable<'a, PillarRows<V>>,
    runs: Vec<WindowRun>,
}

/// A single destination can own a full pillar. Other draws share its rows.
#[derive(Debug)]
pub(crate) enum ChangeRows<'a> {
    Shared {
        opening: &'a PillarRows<usize>,
        pillar: usize,
        range: Range<usize>,
    },
    Exclusive(Vec<usize>),
}

impl std::ops::Deref for ChangeRows<'_> {
    type Target = [usize];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Shared {
                opening,
                pillar,
                range,
            } => &opening.pillars[*pillar].rows[range.start..range.end],
            Self::Exclusive(rows) => rows,
        }
    }
}

/// A pair with no other draws can carry the original row buffers out of
/// the cursor. Only overlapping draws need shared step storage.
#[derive(Debug)]
pub(crate) enum SwapRows<'a> {
    Shared(&'a PillarRows<usize>, [SwapWindow; 2]),
    Exclusive(ExclusiveRows),
}

#[derive(Debug)]
pub(crate) struct ExclusiveRows(Vec<Pillar<usize>>);

/// The swap cursor checks that n windows form n*(n-1)/2 <= usize::MAX pairs.
/// Thus start < n < 2^(BITS/2+1). A width d above the minimum requires
/// at least (d+1)*(d+2)/2 windows in this pillar, so d fits in the
/// remaining bits on both 32- and 64-bit targets, even for a huge minimum.
#[derive(Debug)]
pub(crate) struct SwapWindow {
    pillar: usize,
    offset: usize,
}

impl SwapWindow {
    const STRIDE: usize = 1 << (usize::BITS / 2 + 1);

    pub(super) fn new(pillar: usize, range: Range<usize>, minimum: usize) -> Self {
        let extra = range.len() - minimum;
        assert!(range.start < Self::STRIDE);
        let base = extra
            .checked_mul(Self::STRIDE)
            .expect("swap width exceeds grid bounds");
        Self {
            pillar,
            offset: base + range.start,
        }
    }

    pub(super) fn range(&self, minimum: usize) -> Range<usize> {
        let start = self.offset % Self::STRIDE;
        let width = minimum + self.offset / Self::STRIDE;
        start..start + width
    }

    fn rows<'a>(&self, opening: &'a PillarRows<usize>) -> &'a [usize] {
        &opening.pillars[self.pillar].rows[self.range(opening.minimum)]
    }
}

impl<'a> SwapRows<'a> {
    pub(super) fn full(opening: &'a PillarRows<usize>, pillars: [usize; 2]) -> Self {
        Self::Shared(
            opening,
            pillars.map(|pillar| SwapWindow { pillar, offset: 0 }),
        )
    }

    pub(crate) fn slices(&self) -> (&[usize], &[usize]) {
        match self {
            Self::Shared(opening, [left, right]) if opening.minimum == 0 => (
                &opening.pillars[left.pillar].rows,
                &opening.pillars[right.pillar].rows,
            ),
            Self::Shared(opening, [left, right]) => (left.rows(opening), right.rows(opening)),
            Self::Exclusive(ExclusiveRows(rows)) => (&rows[0].rows, &rows[1].rows),
        }
    }
}

impl<'a> PillarGroups<'a, usize> {
    /// With windows enabled, only a pillar exactly as wide as the minimum
    /// has a single run with a single start. A full-width final run alone
    /// does not rule out earlier, narrower windows.
    pub(super) fn take_full_pillar(&mut self, rank: usize) -> Option<Vec<usize>> {
        let SnapshotTable::Local(PillarRows { pillars, .. }) = &mut self.pillars else {
            return None;
        };
        let index = if self.runs.is_empty() {
            rank
        } else {
            let (index, range) = locate(pillars, &self.runs, rank);
            let rows = &pillars[index].rows;
            if range.len() != rows.len() || rows.len() != self.runs[0].width {
                return None;
            }
            index
        };
        Some(std::mem::take(&mut pillars[index].rows))
    }

    pub(super) fn take_only_pair(&mut self) -> Option<ExclusiveRows> {
        let SnapshotTable::Local(PillarRows { pillars, .. }) = &mut self.pillars else {
            return None;
        };
        if pillars.len() != 2 || !self.runs.is_empty() {
            return None;
        }
        Some(ExclusiveRows(std::mem::take(pillars)))
    }

    pub(super) fn freeze_change(
        &mut self,
        snapshots: &mut SnapshotWriter<'a, PillarRows<usize>>,
        rank: usize,
    ) -> ChangeRows<'a> {
        let opening = self.pillars.freeze(snapshots);
        let (pillar, range) = locate(&opening.pillars, &self.runs, rank);
        ChangeRows::Shared {
            opening,
            pillar,
            range,
        }
    }

    pub(super) fn freeze_swap(
        &mut self,
        snapshots: &mut SnapshotWriter<'a, PillarRows<usize>>,
        ranks: [usize; 2],
    ) -> SwapRows<'a> {
        let opening = self.pillars.freeze(snapshots);
        if self.runs.is_empty() {
            return SwapRows::full(opening, ranks);
        }
        let windows = ranks.map(|rank| {
            let (pillar, range) = locate(&opening.pillars, &self.runs, rank);
            SwapWindow::new(pillar, range, opening.minimum)
        });
        SwapRows::Shared(opening, windows)
    }
}

impl<V> PillarGroups<'_, V> {
    pub(super) fn len(&self) -> usize {
        self.runs
            .last()
            .map_or_else(|| self.pillars.table().pillars.len(), |run| run.end)
    }

    pub(super) fn get(&self, rank: usize) -> (&V, &[usize]) {
        let pillars = &self.pillars.table().pillars;
        let (index, range) = locate(pillars, &self.runs, rank);
        let pillar = &pillars[index];
        (&pillar.shared_value, &pillar.rows[range])
    }
}

fn locate<V>(pillars: &[Pillar<V>], runs: &[WindowRun], rank: usize) -> (usize, Range<usize>) {
    if runs.is_empty() {
        return (rank, 0..pillars[rank].rows.len());
    }
    let i = runs.partition_point(|run| run.end <= rank);
    let run = &runs[i];
    let start = if i == 0 { rank } else { rank - runs[i - 1].end };
    (run.pillar, start..start + run.width)
}

pub(super) fn collect_pillar_groups<'a, V: Eq + Hash>(
    assigned_entities: impl IntoIterator<Item = (usize, Option<V>)>,
    config: &SubPillarConfig,
) -> PillarGroups<'a, V> {
    let mut grouped: HashMap<V, Vec<usize>> = HashMap::new();
    for (row, value) in assigned_entities {
        if let Some(value) = value {
            grouped.entry(value).or_default().push(row);
        }
    }
    let minimum = config.minimum_size.max(2);
    let mut pillars: Vec<_> = grouped
        .into_iter()
        .filter(|(_, rows)| rows.len() >= minimum)
        .map(|(shared_value, mut rows)| {
            rows.sort_unstable();
            Pillar { shared_value, rows }
        })
        .collect();
    pillars.sort_unstable_by_key(|pillar| pillar.rows[0]);

    let mut runs = Vec::new();
    if config.enabled {
        let mut end = 0usize;
        for (pillar, group) in pillars.iter().enumerate() {
            let len = group.rows.len();
            for width in minimum..=len.min(config.maximum_size.max(minimum)) {
                end = end
                    .checked_add(len - width + 1)
                    .expect("pillar window count exceeds addressable range");
                runs.push(WindowRun { pillar, width, end });
            }
        }
    }
    PillarGroups {
        pillars: SnapshotTable::Local(PillarRows {
            pillars,
            minimum: if config.enabled { minimum } else { 0 },
        }),
        runs,
    }
}

pub(crate) fn intersect_legal_values_for_pillar(
    entities: &[usize],
    mut visit_values: impl FnMut(usize, &mut Vec<usize>),
    intersection: &mut Vec<usize>,
    scratch: &mut Vec<usize>,
) {
    intersection.clear();
    let Some((&first, rest)) = entities.split_first() else {
        return;
    };
    // The first row owns the canonical order. Compact its domain in place;
    // only subsequent rows need independent storage for the membership test.
    visit_values(first, intersection);
    let mut unique = 0;
    for i in 0..intersection.len() {
        let value = intersection[i];
        if !intersection[..unique].contains(&value) {
            intersection[unique] = value;
            unique += 1;
        }
    }
    intersection.truncate(unique);

    for &entity in rest {
        scratch.clear();
        visit_values(entity, scratch);
        scratch.sort_unstable();
        intersection.retain(|value| scratch.binary_search(value).is_ok());
        if intersection.is_empty() {
            break;
        }
    }
}
