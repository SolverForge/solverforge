use super::{Observe, Scan};
use solverforge_core::domain::PlanningSolution;

use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::builder::ValueSource;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::nearby_support::{NearbyTopK, RankedNearbyCandidate};

use super::super::spec::RuntimeScalarRecipe;
use super::slot_identity;

const STATIC_CHANGE_VALUE_SALT: u64 = 0xC4A4_6E00_0000_0000;
const STATIC_CHANGE_ENTITY_SALT: u64 = 0xC4A4_6E00_0000_0001;
const DYNAMIC_CHANGE_VALUE_SALT: u64 = 0xD94E_5CA1_0000_0000;
const DYNAMIC_CHANGE_ENTITY_SALT: u64 = 0xD94E_5CA1_0000_0001;
const NEARBY_CHANGE_ENTITY_START_SALT: u64 = 0xC4A4_6E00_AAAA_0001;
const NEARBY_CHANGE_ENTITY_STRIDE_SALT: u64 = 0xC4A4_6E00_AAAA_0002;
const NEARBY_CHANGE_VALUE_SALT: u64 = 0xC4A4_6E00_AAAA_0003;

enum ChangeValues {
    Range { from: usize, len: usize },
    Buffered(Vec<usize>),
}

/// Visit one source row at a time. Unguided native ranges need only their
/// bounds; providers and guided values use one reusable row buffer.
pub(super) struct ChangeCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    context: MoveStreamContext,
    identity: u64,
    entity_order: Vec<usize>,
    entity_count: usize,
    current_entity: Option<usize>,
    values: ChangeValues,
    value_guided: bool,
    value_salt: u64,
    value_candidate_limit: Option<usize>,
    row_offset: usize,
    value_offset: usize,
    unassigned_pending: bool,
}

impl<'a, S> ChangeCursor<'a, S>
where
    S: PlanningSolution,
{
    pub(super) fn new(
        slot: ScalarSlotRef<'a, S>,
        solution: &S,
        context: MoveStreamContext,
        value_candidate_limit: Option<usize>,
        automatic: bool,
        scan: &mut Scan<impl Observe>,
    ) -> Option<Self> {
        let identity = slot_identity(slot);
        // Adaptive defaults draw from the logical slot, independent of its carrier.
        // Static and explicitly configured selectors retain their seeded streams.
        let (entity_salt, value_salt) = if slot.is_dynamic() && !automatic {
            (DYNAMIC_CHANGE_ENTITY_SALT, DYNAMIC_CHANGE_VALUE_SALT)
        } else {
            (STATIC_CHANGE_ENTITY_SALT, STATIC_CHANGE_VALUE_SALT)
        };
        let entity_count = slot.entity_count(solution);
        let entity_guided =
            slot.has_capability(crate::builder::ScalarAccessCapability::SearchEntityOrder);
        let value_guided =
            slot.has_capability(crate::builder::ScalarAccessCapability::SearchValueOrder);
        let entity_permutation = context.source_permutation(entity_count, entity_salt ^ identity);
        let entity_order = if entity_guided {
            let mut ranked = Vec::with_capacity(entity_count);
            for offset in 0..entity_count {
                scan.check()?;
                let entity = entity_permutation.index(offset);
                let key = scan.read(|| slot.search_entity_order_key(solution, entity))?;
                ranked.push((key.unwrap_or(i64::MAX), offset, entity));
            }
            // The seeded offset breaks ties, so an unstable sort preserves the order.
            ranked.sort_unstable_by_key(|&(key, offset, _)| (key, offset));
            ranked.into_iter().map(|(_, _, entity)| entity).collect()
        } else if context.is_canonical() {
            Vec::new()
        } else {
            let mut order = Vec::with_capacity(entity_count);
            for offset in 0..entity_count {
                scan.check()?;
                order.push(entity_permutation.index(offset));
            }
            order
        };
        let range_start = match slot {
            ScalarSlotRef::Static(native) if !value_guided && native.candidate_values.is_none() => {
                match native.value_source {
                    ValueSource::CountableRange { from, .. } => Some(from),
                    _ => None,
                }
            }
            _ => None,
        };
        let values = match range_start {
            Some(from) => ChangeValues::Range { from, len: 0 },
            None => ChangeValues::Buffered(Vec::new()),
        };
        Some(Self {
            slot,
            context,
            identity,
            entity_order,
            entity_count,
            current_entity: None,
            values,
            value_guided,
            value_salt,
            value_candidate_limit,
            row_offset: 0,
            value_offset: 0,
            unassigned_pending: false,
        })
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        loop {
            let entity_index = if let Some(entity) = self.current_entity {
                entity
            } else {
                if self.row_offset >= self.entity_count {
                    return None;
                }
                let entity_index = self
                    .entity_order
                    .get(self.row_offset)
                    .copied()
                    .unwrap_or(self.row_offset);
                match &mut self.values {
                    ChangeValues::Range { len, .. } => {
                        *len = 0;
                        scan.domain(
                            self.slot,
                            solution,
                            entity_index,
                            self.value_candidate_limit,
                            |_| *len += 1,
                        )?;
                    }
                    ChangeValues::Buffered(values) => {
                        // Cancellation can leave a partial row. Retry from the start in
                        // the same allocation and publish only after the final read.
                        values.clear();
                        scan.domain(
                            self.slot,
                            solution,
                            entity_index,
                            self.value_candidate_limit,
                            |v| values.push(v),
                        )?;
                        if self.value_guided {
                            let row_context = self.context;
                            let value_count = values.len();
                            let mut value_order = (0..value_count)
                                .map(|value_offset| {
                                    let value = values[row_context.selection_index(
                                        value_offset,
                                        value_count,
                                        self.value_salt ^ entity_index as u64 ^ self.identity,
                                    )];
                                    scan.probe()?;
                                    let key = self.slot.search_value_order_key(
                                        solution,
                                        entity_index,
                                        value,
                                    );
                                    Some((key.unwrap_or(i64::MAX), value_offset, value))
                                })
                                .collect::<Option<Vec<_>>>()?;
                            value_order
                                .sort_by_key(|(order, value_offset, _)| (*order, *value_offset));
                            values.clear();
                            values.extend(value_order.into_iter().map(|(_, _, value)| value));
                        }
                    }
                }
                let assigned =
                    scan.read(|| self.slot.current_value(solution, entity_index).is_some())?;
                self.unassigned_pending = assigned && self.slot.allows_unassigned();
                self.current_entity = Some(entity_index);
                entity_index
            };
            scan.check()?;
            let value = match &self.values {
                ChangeValues::Range { from, len } => {
                    (self.value_offset < *len).then(|| from + self.value_offset)
                }
                ChangeValues::Buffered(values) => values.get(self.value_offset).copied(),
            };
            if let Some(value) = value {
                self.value_offset += 1;
                return Some(RuntimeScalarRecipe::Change {
                    slot: self.slot,
                    entity_index,
                    to_value: Some(value),
                });
            }
            if self.unassigned_pending {
                self.unassigned_pending = false;
                return Some(RuntimeScalarRecipe::Change {
                    slot: self.slot,
                    entity_index,
                    to_value: None,
                });
            }
            self.row_offset += 1;
            self.value_offset = 0;
            self.current_entity = None;
        }
    }
}

/// LAZY NEARBY CHANGE — one row in memory at a time.
///
/// Both native and dynamic carriers stream: only the reached row invokes its
/// source callbacks (nearby values or the ordinary row fallback) at entry,
/// into a reusable ranked scratch. Ranking, ordering, recipe ownership, and
/// the no-substitution behavior are shared by both carriers.
pub(super) struct NearbyChangeCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    max_nearby: usize,
    source_limit: usize,
    context: MoveStreamContext,
    entity_count: usize,
    entity_offset: usize,
    values: Vec<usize>,
    value_offset: usize,
    source_loaded: bool,
    unassigned_pending: bool,
}

impl<'a, S> NearbyChangeCursor<'a, S>
where
    S: PlanningSolution,
{
    pub(super) fn new(
        slot: ScalarSlotRef<'a, S>,
        solution: &S,
        context: MoveStreamContext,
        max_nearby: usize,
        source_limit: usize,
    ) -> Self {
        let entity_count = slot.entity_count(solution);
        Self {
            slot,
            max_nearby,
            source_limit,
            context,
            entity_count,
            entity_offset: 0,
            values: Vec::new(),
            value_offset: 0,
            source_loaded: false,
            unassigned_pending: false,
        }
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        while self.entity_offset < self.entity_count {
            let entity_index = ordered_entity(
                self.entity_count,
                self.entity_offset,
                self.context,
                NEARBY_CHANGE_ENTITY_START_SALT,
                NEARBY_CHANGE_ENTITY_STRIDE_SALT,
                slot_identity(self.slot),
            );
            if !self.source_loaded {
                self.values = rank_nearby_values(
                    self.slot,
                    solution,
                    entity_index,
                    self.max_nearby,
                    self.source_limit,
                    self.context,
                    scan,
                )?;
                self.value_offset = 0;
                self.unassigned_pending = self.slot.allows_unassigned()
                    && scan.read(|| self.slot.current_value(solution, entity_index).is_some())?;
                scan.check()?;
                self.source_loaded = true;
            }
            if let Some(&value) = self.values.get(self.value_offset) {
                self.value_offset += 1;
                return Some(RuntimeScalarRecipe::Change {
                    slot: self.slot,
                    entity_index,
                    to_value: Some(value),
                });
            }
            if self.unassigned_pending {
                self.unassigned_pending = false;
                return Some(RuntimeScalarRecipe::Change {
                    slot: self.slot,
                    entity_index,
                    to_value: None,
                });
            }
            self.entity_offset += 1;
            self.values.clear();
            self.value_offset = 0;
            self.source_loaded = false;
        }
        None
    }
}

fn rank_nearby_values<S>(
    slot: ScalarSlotRef<'_, S>,
    solution: &S,
    entity_index: usize,
    max_nearby: usize,
    source_limit: usize,
    context: MoveStreamContext,
    scan: &mut Scan<impl Observe>,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
{
    if max_nearby == 0 || source_limit == 0 {
        return Some(Vec::new());
    }
    let current = scan.read(|| slot.current_value(solution, entity_index))?;
    let dynamic = slot.is_dynamic();
    let mut selected = NearbyTopK::new(max_nearby);
    let mut order = 0usize;
    let mut visit = |value, scan: &mut Scan<_>| {
        scan.probe()?;
        let source_order = order;
        order += 1;
        if current == Some(value)
            || (dynamic
                && !scan.read(|| slot.value_is_legal(solution, entity_index, Some(value)))?)
        {
            return Some(());
        }
        scan.probe()?;
        selected.push(RankedNearbyCandidate {
            candidate: value,
            distance: slot
                .nearby_value_distance(solution, entity_index, value)
                .unwrap_or(source_order as f64),
            order: source_order,
        });
        Some(())
    };
    scan.probe()?;
    let row_supplied =
        slot.visit_nearby_value_candidates(solution, entity_index, source_limit, &mut |v| {
            let _ = visit(v, scan);
        });
    if !row_supplied {
        scan.probe()?;
        slot.visit_candidate_values(solution, entity_index, Some(source_limit), &mut |v| {
            let _ = visit(v, scan);
        });
    }
    scan.check()?;
    let mut values = selected.finish();
    context.apply_selection_order(
        &mut values,
        NEARBY_CHANGE_VALUE_SALT ^ entity_index as u64 ^ slot_identity(slot),
    );
    Some(values)
}

fn ordered_entity(
    entity_count: usize,
    entity_offset: usize,
    context: MoveStreamContext,
    start_salt: u64,
    stride_salt: u64,
    identity: u64,
) -> usize {
    if entity_count <= 1 {
        return 0;
    }
    let start = context.start_offset(entity_count, start_salt ^ identity);
    let stride = context.stride(entity_count, stride_salt ^ identity);
    (start + entity_offset * stride) % entity_count
}
