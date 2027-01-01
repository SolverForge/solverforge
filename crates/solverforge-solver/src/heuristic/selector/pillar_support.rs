use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use super::pillar::{Pillar, SubPillarConfig};

/// One run covers every start position for a given pillar and width.
struct WindowRun {
    pillar: usize,
    width: usize,
    end: usize,
}

pub(super) struct PillarGroups<V> {
    pillars: Vec<Pillar<V>>,
    runs: Vec<WindowRun>,
}

impl<V> PillarGroups<V> {
    pub(super) fn len(&self) -> usize {
        self.runs.last().map_or(self.pillars.len(), |run| run.end)
    }

    fn locate(&self, rank: usize) -> (usize, Range<usize>, bool) {
        if self.runs.is_empty() {
            return (rank, 0..self.pillars[rank].rows.len(), true);
        }
        let i = self.runs.partition_point(|run| run.end <= rank);
        let run = &self.runs[i];
        let start = if i == 0 {
            rank
        } else {
            rank - self.runs[i - 1].end
        };
        let last = rank + 1 == run.end
            && self
                .runs
                .get(i + 1)
                .is_none_or(|next| next.pillar != run.pillar);
        (run.pillar, start..start + run.width, last)
    }

    pub(super) fn get(&self, rank: usize) -> (&V, &[usize]) {
        let (index, range, _) = self.locate(rank);
        let pillar = &self.pillars[index];
        (&pillar.shared_value, &pillar.rows[range])
    }

    /// Change visits ranks in order. Only its last window's final destination
    /// can take the row buffer; a capped final window is a suffix.
    pub(super) fn change_rows(&mut self, rank: usize, final_destination: bool) -> Vec<usize> {
        let (index, range, last) = self.locate(rank);
        let rows = &mut self.pillars[index].rows;
        if final_destination && last {
            rows.drain(..range.start);
            std::mem::take(rows)
        } else {
            rows[range].to_vec()
        }
    }
}

pub(super) fn collect_pillar_groups<V: Eq + Hash>(
    assigned_entities: impl IntoIterator<Item = (usize, Option<V>)>,
    config: &SubPillarConfig,
) -> PillarGroups<V> {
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
    PillarGroups { pillars, runs }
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
