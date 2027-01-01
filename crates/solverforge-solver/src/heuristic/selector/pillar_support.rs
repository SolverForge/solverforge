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

// A one-based slot leaves the zero niche for ready rows. Even two
// full-width window coordinates fit the scalar recipe without a box per draw.
use std::num::NonZeroUsize;
fn slot(id: usize) -> NonZeroUsize {
    NonZeroUsize::new(id + 1).expect("opening slot")
}
#[derive(Debug)]
pub(crate) enum ChangeRows<'a> {
    Indexed(NonZeroUsize, usize, Range<usize>),
    Ready(ChangeInput<'a>),
}
#[derive(Debug)]
pub(crate) enum ChangeInput<'a> {
    Shared(&'a [usize]),
    Exclusive(Vec<usize>),
    Window(Box<(Vec<usize>, Range<usize>)>),
}
impl<'a> ChangeRows<'a> {
    pub(super) fn exclusive(rows: Vec<usize>) -> Self {
        Self::Ready(ChangeInput::Exclusive(rows))
    }
    pub(super) fn shared(
        opening: &'a PillarRows<usize>,
        pillar: usize,
        range: Range<usize>,
    ) -> Self {
        Self::Ready(ChangeInput::Shared(&opening.pillars[pillar].rows[range]))
    }
    pub(crate) fn into_owned(self, mut opening: PillarRows<usize>) -> Self {
        let Self::Indexed(_, pillar, range) = self else {
            unreachable!("only indexed changes own an opening")
        };
        let rows = opening.pillars.swap_remove(pillar).rows;
        if range.len() == rows.len() {
            Self::exclusive(rows)
        } else {
            Self::Ready(ChangeInput::Window(Box::new((rows, range))))
        }
    }
    pub(crate) fn opening_id(&self) -> Option<usize> {
        match self {
            Self::Indexed(id, ..) => Some(id.get() - 1),
            _ => None,
        }
    }
    pub(crate) fn resolve<'v>(&self, opening: &'v PillarRows<usize>) -> ChangeRows<'v> {
        let Self::Indexed(_, pillar, range) = self else {
            unreachable!("only indexed changes need resolution")
        };
        ChangeRows::shared(opening, *pillar, range.start..range.end)
    }
}
impl std::ops::Deref for ChangeRows<'_> {
    type Target = [usize];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Ready(ChangeInput::Shared(rows)) => rows,
            Self::Ready(ChangeInput::Exclusive(rows)) => rows,
            Self::Ready(ChangeInput::Window(w)) => &w.0[w.1.start..w.1.end],
            Self::Indexed(..) => unreachable!("unresolved pillar change"),
        }
    }
}
#[derive(Debug)]
pub(crate) enum SwapRows<'a> {
    Indexed(NonZeroUsize, [SwapWindow; 2]),
    Ready(SwapInput<'a>),
}
#[derive(Debug)]
pub(crate) enum SwapInput<'a> {
    Shared(&'a [usize], &'a [usize]),
    Owned(ExclusiveRows),
}
#[derive(Debug)]
pub(crate) struct WholePair(Vec<Pillar<usize>>);
#[derive(Debug)]
pub(crate) enum ExclusiveRows {
    Full(WholePair),
    Windows(Box<(PillarRows<usize>, [SwapWindow; 2])>),
}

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
    pub(crate) fn into_owned(self, mut opening: PillarRows<usize>) -> Self {
        let Self::Indexed(_, windows) = self else {
            unreachable!("only indexed swaps own an opening")
        };
        if opening.minimum != 0 {
            return Self::exclusive(ExclusiveRows::Windows(Box::new((opening, windows))));
        }
        let [a, b] = windows.map(|w| w.pillar);
        opening.pillars.swap(0, a);
        opening.pillars.swap(1, if b == 0 { a } else { b });
        opening.pillars.truncate(2);
        Self::exclusive(ExclusiveRows::Full(WholePair(opening.pillars)))
    }

    pub(crate) fn opening_id(&self) -> Option<usize> {
        match self {
            Self::Indexed(id, _) => Some(id.get() - 1),
            _ => None,
        }
    }

    pub(crate) fn resolve<'v>(&self, opening: &'v PillarRows<usize>) -> SwapRows<'v> {
        let Self::Indexed(_, windows) = self else {
            unreachable!("only indexed swaps need resolution")
        };
        SwapRows::shared(opening, windows)
    }
    pub(super) fn exclusive(rows: ExclusiveRows) -> Self {
        Self::Ready(SwapInput::Owned(rows))
    }
    fn shared(opening: &'a PillarRows<usize>, [a, b]: &[SwapWindow; 2]) -> Self {
        if opening.minimum == 0 {
            Self::full(opening, [a.pillar, b.pillar])
        } else {
            Self::Ready(SwapInput::Shared(a.rows(opening), b.rows(opening)))
        }
    }
    pub(super) fn full(opening: &'a PillarRows<usize>, [a, b]: [usize; 2]) -> Self {
        Self::Ready(SwapInput::Shared(
            &opening.pillars[a].rows,
            &opening.pillars[b].rows,
        ))
    }
    pub(crate) fn slices(&self) -> (&[usize], &[usize]) {
        match self {
            Self::Ready(SwapInput::Shared(a, b)) => (a, b),
            Self::Ready(SwapInput::Owned(ExclusiveRows::Full(WholePair(rows)))) => {
                (&rows[0].rows, &rows[1].rows)
            }
            Self::Ready(SwapInput::Owned(ExclusiveRows::Windows(w))) => {
                (w.1[0].rows(&w.0), w.1[1].rows(&w.0))
            }
            Self::Indexed(..) => unreachable!("unresolved pillar swap"),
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
        Some(ExclusiveRows::Full(WholePair(std::mem::take(pillars))))
    }

    pub(super) fn freeze_change(
        &mut self,
        snapshots: &mut SnapshotWriter<'a, PillarRows<usize>>,
        rank: usize,
    ) -> ChangeRows<'a> {
        let table = self.pillars.table_with(snapshots);
        let (pillar, range) = locate(&table.pillars, &self.runs, rank);
        match self.pillars.publish(snapshots) {
            Ok(opening) => ChangeRows::shared(opening, pillar, range),
            Err(id) => ChangeRows::Indexed(slot(id), pillar, range),
        }
    }

    pub(super) fn freeze_swap(
        &mut self,
        snapshots: &mut SnapshotWriter<'a, PillarRows<usize>>,
        ranks: [usize; 2],
    ) -> SwapRows<'a> {
        let published = self.pillars.publish(snapshots);
        if self.runs.is_empty() {
            return match published {
                Ok(opening) => SwapRows::full(opening, ranks),
                Err(id) => SwapRows::Indexed(
                    slot(id),
                    ranks.map(|pillar| SwapWindow { pillar, offset: 0 }),
                ),
            };
        }
        let table = match published {
            Ok(opening) => opening,
            Err(id) => snapshots.get(id),
        };
        let windows = ranks.map(|rank| {
            let (pillar, range) = locate(&table.pillars, &self.runs, rank);
            SwapWindow::new(pillar, range, table.minimum)
        });
        match published {
            Ok(opening) => SwapRows::shared(opening, &windows),
            Err(id) => SwapRows::Indexed(slot(id), windows),
        }
    }
}

impl<'a, V> PillarGroups<'a, V> {
    pub(super) fn view<'v>(
        &'v self,
        snapshots: Option<&'v SnapshotWriter<'a, PillarRows<V>>>,
    ) -> PillarView<'v, V> {
        let table = match snapshots {
            Some(writer) => self.pillars.table_with(writer),
            None => self.pillars.table(),
        };
        PillarView {
            pillars: &table.pillars,
            runs: &self.runs,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.view(None).len()
    }

    #[cfg(test)]
    pub(super) fn get(&self, rank: usize) -> (&V, &[usize]) {
        self.view(None).get(rank)
    }
}

pub(super) struct PillarView<'v, V> {
    pillars: &'v [Pillar<V>],
    runs: &'v [WindowRun],
}

impl<'v, V> PillarView<'v, V> {
    pub(super) fn len(&self) -> usize {
        self.runs.last().map_or(self.pillars.len(), |run| run.end)
    }

    pub(super) fn get(&self, rank: usize) -> (&'v V, &'v [usize]) {
        let (index, range) = locate(self.pillars, self.runs, rank);
        let pillar = &self.pillars[index];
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
