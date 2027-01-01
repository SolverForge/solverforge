use super::super::spec::RuntimeScalarRecipe;
use super::{draws::Draw, CandidateId};
use super::{
    slot_identity, BoundScalarLeaf, MoveStreamContext, Observe, ScalarNeighborhoodSpec,
    ScalarRuinStreamState, Scan,
};
use crate::builder::context::scalar_access::ScalarSlotRef;
use rand::rngs::SmallRng;
use rand::RngExt;
use solverforge_config::{RecreateHeuristicType, SelectionOrder};
use solverforge_core::domain::PlanningSolution;
use std::collections::{HashMap, VecDeque};

#[cfg(test)]
#[path = "ruin_tests.rs"]
mod tests;

// Keep only the undrawn suffix when a step ends early. Consecutive skipped
// openings on the same population share one run, not a vector of recipes.
struct Draws {
    rng: SmallRng,
    runs: VecDeque<(usize, usize)>,
    partial: Option<std::ops::Range<usize>>,
}

impl Draws {
    fn new(rng: SmallRng) -> Self {
        Self {
            rng,
            runs: VecDeque::new(),
            partial: None,
        }
    }

    fn reserve(&mut self, entities: usize, batches: usize) {
        if entities == 0 || batches == 0 {
            return;
        }
        if let Some((_, left)) = self.runs.back_mut().filter(|(count, _)| *count == entities) {
            if let Some(total) = left.checked_add(batches) {
                *left = total;
                return;
            }
        }
        self.runs.push_back((entities, batches));
    }

    // Only the current opening needs the partial Fisher-Yates permutation.
    // Older runs advance the exact same ranges without materializing indexes.
    fn next(
        &mut self,
        min: usize,
        max: usize,
        work: &mut impl Observe,
        mut swap: impl FnMut(usize, usize, usize),
    ) -> Option<()> {
        let (count, left) = self.runs.front_mut()?;
        let entities = *count;
        if self.partial.is_none() {
            if work.stopped() {
                return None;
            }
            let min = min.min(entities);
            let max = max.min(entities);
            let size = if min == max {
                min
            } else {
                if let Some(cost) = work.meter() {
                    cost.probes += 1;
                }
                self.rng.random_range(min..=max)
            };
            self.partial = Some(0..size);
        }
        let range = self.partial.as_mut()?;
        while range.start < range.end {
            if work.stopped() {
                return None;
            }
            let index = range.next()?;
            let other = self.rng.random_range(index..entities);
            if let Some(cost) = work.meter() {
                cost.index_rows += 1;
            }
            swap(index, other, range.end);
        }
        self.partial = None;
        *left -= 1;
        if *left == 0 {
            self.runs.pop_front();
        }
        Some(())
    }
}

// Bound the reverse walk; larger batches use the sparse permutation so
// generation stays linear in the number of draws.
const IN_PLACE_LIMIT: usize = 16;

fn resolve_swaps(mut swaps: &mut [usize]) {
    // Resolve from the back so the prefix still contains raw swap targets.
    // Before swap i, the selected position can only have been written by
    // an earlier swap targeting it. Follow each such write to its source.
    while let Some((entity, prefix)) = swaps.split_last_mut() {
        for (index, &target) in prefix.iter().enumerate().rev() {
            if target == *entity {
                *entity = index;
            }
        }
        swaps = prefix;
    }
}

// One allocation per leaf. Only the unfinished draw ranges survive a close;
// the sparse permutation is meaningful only on retry of the same opening.
pub(super) struct Stream {
    draws: Draws,
    displaced: HashMap<usize, usize>,
    batch: Vec<usize>,
}

impl Stream {
    pub(super) fn new(rng: SmallRng) -> Self {
        Self {
            draws: Draws::new(rng),
            displaced: HashMap::new(),
            batch: Vec::new(),
        }
    }
}

// Only assigned rows need a recreation witness for batch eligibility.
#[derive(PartialEq, Eq)]
enum Eligibility {
    Unassigned,
    Assigned,
    Recreatable,
}

pub(super) struct RuinRecreateCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    opening: Option<Box<Stream>>,
    context: MoveStreamContext,
    min: usize,
    max: usize,
    len: usize,
    pub(super) offset: usize,
    batches: Vec<Vec<usize>>,
    pub(super) schedule: Vec<Draw>,
    snapshot: Option<Vec<Eligibility>>,
    value_candidate_limit: Option<usize>,
    recreate_heuristic_type: RecreateHeuristicType,
}

impl<'a, S: PlanningSolution> RuinRecreateCursor<'a, S> {
    pub(super) fn new(
        leaf: &BoundScalarLeaf<'a, S>,
        stream: &mut ScalarRuinStreamState,
        entities: usize,
        context: MoveStreamContext,
    ) -> Self {
        let ScalarNeighborhoodSpec::RuinRecreate {
            min_ruin_count,
            max_ruin_count,
            moves_per_step,
            value_candidate_limit,
            recreate_heuristic_type,
        } = *leaf.spec
        else {
            unreachable!()
        };
        let len = if entities == 0 { 0 } else { moves_per_step };
        Self {
            slot: leaf.slot,
            opening: (len != 0).then(|| {
                let mut opening = stream
                    .stream
                    .take()
                    .expect("one live cursor per scalar ruin stream");
                opening.draws.reserve(entities, len);
                opening
            }),
            context,
            min: min_ruin_count,
            max: max_ruin_count,
            len,
            offset: 0,
            batches: Vec::new(),
            schedule: Vec::new(),
            snapshot: None,
            value_candidate_limit,
            recreate_heuristic_type,
        }
    }

    pub(super) fn reclaim(&mut self, stream: &mut ScalarRuinStreamState) {
        if let Some(mut opening) = self.opening.take() {
            opening.displaced.clear();
            opening.batch.clear();
            debug_assert!(stream.stream.is_none());
            stream.stream = Some(opening);
        }
    }

    fn source(&self, offset: usize) -> usize {
        self.context.selection_index(
            offset,
            self.len,
            0x5CA1_A2C0_7A11_0001 ^ slot_identity(self.slot),
        )
    }

    pub(super) fn prepare(&mut self, work: &mut impl Observe) -> Option<()> {
        if self.offset == self.len {
            return None;
        }
        if self.context.selection_order() == SelectionOrder::Random && self.schedule.is_empty() {
            let mut scan = Scan::new(&mut *work);
            scan.check()?;
            let mut schedule = Vec::with_capacity(self.len);
            for _ in 0..self.len {
                scan.check()?;
                schedule.push(Draw::default());
            }
            for offset in 0..self.len {
                scan.probe()?;
                let source = self.source(offset);
                schedule[offset].source = Some(source);
                schedule[source].remaining += 1;
            }
            self.schedule = schedule;
        }
        if self.batches.len() == self.len {
            return Some(());
        }
        let opening = self.opening.as_deref_mut()?;
        let draws = &mut opening.draws;
        while draws.runs.len() > 1 || draws.runs.front()?.1 > self.len {
            draws.next(self.min, self.max, work, |_, _, _| {})?;
        }
        if self.batches.is_empty() {
            if work.stopped() {
                return None;
            }
            self.batches.reserve_exact(self.len);
        }
        while self.batches.len() < self.len {
            if self
                .schedule
                .get(self.batches.len())
                .is_some_and(|s| s.remaining == 0)
            {
                draws.next(self.min, self.max, work, |_, _, _| {})?;
                self.batches.push(Vec::new());
                continue;
            }
            draws.next(self.min, self.max, work, |index, other, size| {
                if index == 0 {
                    opening.batch.reserve_exact(size);
                }
                if size <= IN_PLACE_LIMIT {
                    opening.batch.push(other);
                    return;
                }
                let displaced = &mut opening.displaced;
                let at_index = displaced.get(&index).copied().unwrap_or(index);
                opening
                    .batch
                    .push(displaced.insert(other, at_index).unwrap_or(other));
            })?;
            if opening.batch.len() <= IN_PLACE_LIMIT {
                resolve_swaps(&mut opening.batch);
            } else {
                opening.displaced.clear();
            }
            self.batches.push(std::mem::take(&mut opening.batch));
        }
        Some(())
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<(Option<CandidateId>, Option<RuntimeScalarRecipe<'a, S>>)> {
        if self.snapshot.is_none() {
            let count = self.slot.entity_count(solution);
            let mut rows = Vec::with_capacity(count);
            for entity in 0..count {
                rows.push(
                    if scan.read(|| self.slot.current_value(solution, entity).is_some())? {
                        Eligibility::Assigned
                    } else {
                        Eligibility::Unassigned
                    },
                );
            }
            // Keep the domain pass and its work charges even for unassigned rows.
            let witness_limit = Some(self.value_candidate_limit.unwrap_or(1).min(1));
            for (entity, row) in rows.iter_mut().enumerate() {
                scan.domain(self.slot, solution, entity, witness_limit, |_| {
                    if *row == Eligibility::Assigned {
                        *row = Eligibility::Recreatable;
                    }
                })?;
            }
            self.snapshot = Some(rows);
        }
        let snapshot = self.snapshot.as_ref()?;
        while self.offset < self.len {
            // The assignment and domain snapshot is immutable throughout this opening.
            scan.probe()?;
            let draw = (!self.schedule.is_empty()).then(|| CandidateId::new(self.offset));
            let source = if let Some(id) = draw {
                let source = self.schedule[id.index()].source.expect("pending draw");
                let entry = &self.schedule[source];
                if entry.remaining == 0 {
                    self.offset += 1;
                    continue;
                }
                if entry.stored.is_some() {
                    self.offset += 1;
                    return Some((draw, None));
                }
                source
            } else {
                self.source(self.offset)
            };
            let batch = &self.batches[source];
            let mut has_assigned = false;
            for &entity in batch {
                if scan.read(|| snapshot[entity] != Eligibility::Unassigned)? {
                    has_assigned = true;
                    break;
                }
            }
            let mut required_recreatable = true;
            if !self.slot.allows_unassigned() {
                for &entity in batch {
                    if scan.read(|| snapshot[entity] != Eligibility::Unassigned)?
                        && !scan.read(|| snapshot[entity] == Eligibility::Recreatable)?
                    {
                        required_recreatable = false;
                        break;
                    }
                }
            }
            self.offset += 1;
            if !has_assigned || !required_recreatable {
                self.batches[source] = Vec::new();
                if let Some(entry) = self.schedule.get_mut(source) {
                    entry.remaining = 0;
                }
                continue;
            }
            let entity_indices = std::mem::take(&mut self.batches[source]);
            return Some((
                draw,
                Some(RuntimeScalarRecipe::RuinRecreate {
                    slot: self.slot,
                    entity_indices,
                    value_candidate_limit: self.value_candidate_limit,
                    recreate_heuristic_type: self.recreate_heuristic_type,
                }),
            ));
        }
        None
    }
}
