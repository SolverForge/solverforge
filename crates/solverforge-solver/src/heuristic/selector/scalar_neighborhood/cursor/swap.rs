use super::{Observe, Scan};
use solverforge_core::domain::PlanningSolution;

use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::builder::ValueSource;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::nearby_support::{NearbyTopK, RankedNearbyCandidate};

use super::super::spec::RuntimeScalarRecipe;
use super::slot_identity;

const SWAP_LEFT_SALT: u64 = 0x5A09_5CA1_AA00_0001;
const SWAP_RIGHT_SALT: u64 = 0x5A09_5CA1_AA00_0002;
const NEARBY_SWAP_ENTITY_START_SALT: u64 = 0x5A09_5CA1_AAAA_0001;
const NEARBY_SWAP_ENTITY_STRIDE_SALT: u64 = 0x5A09_5CA1_AAAA_0002;
const NEARBY_SWAP_TARGET_SALT: u64 = 0x5A09_5CA1_AAAA_0003;
const ENTITY_STRIDE_MIX: u64 = 0xD1B5_4A32_D192_ED03;

/// Complete scalar exchange enumeration for one frozen slot.
///
/// Adaptive defaults read just the reached pairs on both carriers so the
/// scheduler observes the same work. Other native streams snapshot all rows
/// on first pull. Native range bounds remain frozen at open in either case.
pub(super) struct SwapCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    current_values: Option<Vec<SnapshotValue>>,
    legality: Option<StaticSwapLegality>,
    context: MoveStreamContext,
    entity_order: Vec<usize>,
    left_offset: usize,
    right_offset: usize,
}

/// A uniform domain gives the same answer at every destination. Store that
/// answer alongside the assignment tag without reserving a sentinel index.
// Keep full-width indices (including usize::MAX) without a word of padding
// per row. Read the packed index by value, never by reference.
#[repr(C, packed)]
struct SnapshotValue {
    index: usize,
    flags: u8,
}

const _: () = assert!(size_of::<SnapshotValue>() == size_of::<usize>() + 1);

impl SnapshotValue {
    const ASSIGNED: u8 = 1;
    const ACCEPTED: u8 = 2;

    fn new(value: Option<usize>, accepted: bool) -> Self {
        Self {
            index: value.unwrap_or_default(),
            flags: u8::from(value.is_some()) | (u8::from(accepted) << 1),
        }
    }

    fn value(&self) -> Option<usize> {
        (self.flags & Self::ASSIGNED != 0).then_some(self.index)
    }

    fn accepted(&self) -> bool {
        self.flags & Self::ACCEPTED != 0
    }
}

/// Value legality of a native slot, resolved once at cursor open.
#[derive(Clone, Copy)]
pub(super) enum StaticSwapLegality {
    /// An empty value source: any assigned value may be exchanged.
    AnyAssigned,
    /// A counted or ranged source: values `from..to`, read at open.
    Range { from: usize, to: usize },
    /// A per-entity slice source, looked up in the borrowed slice.
    EntitySlice,
}

impl StaticSwapLegality {
    fn uniform_accepts(self, value: Option<usize>, allows_unassigned: bool) -> bool {
        match self {
            Self::AnyAssigned => value.is_some(),
            Self::Range { from, to } => match value {
                Some(v) => from <= v && v < to,
                None => allows_unassigned,
            },
            Self::EntitySlice => unreachable!("entity slices require a destination"),
        }
    }

    pub(super) fn of<S>(value_source: &ValueSource<S>, solution: &S) -> Self {
        match *value_source {
            ValueSource::Empty => Self::AnyAssigned,
            ValueSource::CountableRange { from, to } => Self::Range { from, to },
            ValueSource::SolutionCount {
                count_fn,
                provider_index,
            } => Self::Range {
                from: 0,
                to: count_fn(solution, provider_index),
            },
            ValueSource::EntitySlice { .. } => Self::EntitySlice,
        }
    }
}

impl<'a, S> SwapCursor<'a, S>
where
    S: PlanningSolution,
{
    pub(super) fn new(
        slot: ScalarSlotRef<'a, S>,
        solution: &S,
        context: MoveStreamContext,
        legality: Option<StaticSwapLegality>,
        automatic: bool,
        scan: &mut Scan<impl Observe>,
    ) -> Option<Self> {
        let current_values = if slot.is_dynamic() || automatic {
            None
        } else {
            let count = slot.entity_count(solution);
            let mut values = Vec::with_capacity(count);
            for entity in 0..count {
                let value = scan.read(|| slot.current_value(solution, entity))?;
                let accepted = match legality {
                    Some(StaticSwapLegality::EntitySlice) | None => false,
                    Some(domain) => domain.uniform_accepts(value, slot.allows_unassigned()),
                };
                values.push(SnapshotValue::new(value, accepted));
            }
            Some(values)
        };
        let entity_order = Self::guided_entity_order(slot, solution, &context, scan)?;
        Some(Self {
            slot,
            current_values,
            legality,
            context,
            entity_order,
            left_offset: 0,
            right_offset: 0,
        })
    }

    fn guided_entity_order(
        slot: ScalarSlotRef<'_, S>,
        solution: &S,
        context: &MoveStreamContext,
        scan: &mut Scan<impl Observe>,
    ) -> Option<Vec<usize>> {
        // Guided swap ordering: when the slot declares a search entity order
        // key, entities sort by ascending key with the seeded-random left
        // permutation as tie-break; the pair filters then run over this
        // sequence. Without a key, left offsets are already entity indices.
        if !slot.has_capability(crate::builder::ScalarAccessCapability::SearchEntityOrder) {
            return Some(Vec::new());
        }
        let count = slot.entity_count(solution);
        if count <= 1 {
            return Some(Vec::new());
        }
        let identity = slot_identity(slot);
        let permutation = context.source_permutation(count, SWAP_LEFT_SALT ^ identity);
        let mut order = (0..count)
            .map(|offset| {
                let entity_index = permutation.index(offset);
                scan.probe()?;
                Some((
                    slot.search_entity_order_key(solution, entity_index)
                        .unwrap_or(i64::MAX),
                    offset,
                    entity_index,
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        // The offset breaks every tie; stable sorting would allocate scratch.
        order.sort_unstable_by_key(|(key, offset, _)| (*key, *offset));
        Some(
            order
                .into_iter()
                .map(|(_, _, entity_index)| entity_index)
                .collect(),
        )
    }

    fn entity_count(&self, solution: &S) -> usize {
        match &self.current_values {
            Some(values) => values.len(),
            None => self.slot.entity_count(solution),
        }
    }

    fn ordered_left_entity(&self, offset: usize) -> usize {
        self.entity_order.get(offset).copied().unwrap_or(offset)
    }

    fn current_value(&self, solution: &S, entity_index: usize) -> Option<usize> {
        match &self.current_values {
            Some(values) => values[entity_index].value(),
            None => self.slot.current_value(solution, entity_index),
        }
    }

    fn destination_is_legal(
        &self,
        solution: &S,
        entity_index: usize,
        value: Option<usize>,
    ) -> bool {
        match self.legality {
            Some(StaticSwapLegality::EntitySlice) | None => {
                self.slot
                    .swap_destination_is_legal(solution, entity_index, value)
            }
            Some(domain) => domain.uniform_accepts(value, self.slot.allows_unassigned()),
        }
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        let entity_count = self.entity_count(solution);
        let canonical = self.context.is_canonical();
        let uniform_snapshot = match self.legality {
            Some(StaticSwapLegality::EntitySlice) | None => None,
            Some(_) => self.current_values.as_deref(),
        };
        while self.left_offset < entity_count {
            let left_entity_index = self.ordered_left_entity(self.left_offset);
            // Canonical pairs below the diagonal need only the orientation
            // probe. Keep each stop point for observers; for () this loop
            // reduces to advancing the offset to the first possible partner.
            if canonical {
                while self.right_offset <= left_entity_index {
                    scan.probe()?;
                    self.right_offset += 1;
                }
            }
            while self.right_offset < entity_count {
                let right_entity_index = if canonical {
                    scan.probe()?;
                    self.right_offset
                } else {
                    let right = self.context.selection_index(
                        self.right_offset,
                        entity_count,
                        SWAP_RIGHT_SALT
                            ^ left_entity_index as u64
                            ^ self.slot.variable_index() as u64
                            ^ ENTITY_STRIDE_MIX,
                    );
                    scan.probe()?;
                    if left_entity_index >= right {
                        self.right_offset += 1;
                        continue;
                    }
                    right
                };
                let legal = if let Some(values) = uniform_snapshot {
                    let left = scan.read(|| &values[left_entity_index])?;
                    let right = scan.read(|| &values[right_entity_index])?;
                    // Uniform legality is a function of the value, so equal
                    // values always have identical flags.
                    (left.index != right.index || left.flags != right.flags)
                        && scan.read(|| right.accepted())?
                        && scan.read(|| left.accepted())?
                } else {
                    let left = scan.read(|| self.current_value(solution, left_entity_index))?;
                    let right = scan.read(|| self.current_value(solution, right_entity_index))?;
                    left != right
                        && scan.read(|| {
                            self.destination_is_legal(solution, left_entity_index, right)
                        })?
                        && scan.read(|| {
                            self.destination_is_legal(solution, right_entity_index, left)
                        })?
                };
                scan.check()?;
                self.right_offset += 1;
                if !legal {
                    continue;
                }
                return Some(RuntimeScalarRecipe::Swap {
                    slot: self.slot,
                    entity_indices: [left_entity_index, right_entity_index],
                });
            }
            self.left_offset += 1;
            self.right_offset = 0;
        }
        None
    }
}

/// LAZY NEARBY SWAP — one left row in memory at a time.
///
/// Both native and dynamic carriers stream: each reached left row invokes
/// the nearby entity callbacks (or the finite-row fallback) at entry into a
/// reusable ranked scratch. Structural source availability is validated
/// before this cursor is constructed; an empty row is simply an empty row,
/// never an all-entity substitute.
pub(super) struct NearbySwapCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    max_nearby: usize,
    orientation: NearbyOrientation,
    entity_count: usize,
    context: MoveStreamContext,
    left_offset: usize,
    right_entities: Vec<usize>,
    right_offset: usize,
    source_loaded: bool,
}

impl<'a, S> NearbySwapCursor<'a, S>
where
    S: PlanningSolution,
{
    pub(super) fn new(
        slot: ScalarSlotRef<'a, S>,
        solution: &S,
        context: MoveStreamContext,
        max_nearby: usize,
    ) -> Self {
        let orientation = if slot.is_dynamic() {
            NearbyOrientation::DynamicDirectional
        } else {
            NearbyOrientation::StaticCanonical
        };
        let entity_count = slot.entity_count(solution);
        Self {
            slot,
            max_nearby,
            orientation,
            entity_count,
            context,
            left_offset: 0,
            right_entities: Vec::new(),
            right_offset: 0,
            source_loaded: false,
        }
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        while self.left_offset < self.entity_count {
            let left_entity_index = ordered_entity(
                self.entity_count,
                self.left_offset,
                self.context,
                NEARBY_SWAP_ENTITY_START_SALT,
                NEARBY_SWAP_ENTITY_STRIDE_SALT,
                slot_identity(self.slot),
            );
            if !self.source_loaded {
                scan.check()?;
                self.right_entities =
                    rank_nearby_entities(solution, left_entity_index, self, scan)?;
                self.right_offset = 0;
                self.source_loaded = true;
            }
            if let Some(&right_entity_index) = self.right_entities.get(self.right_offset) {
                self.right_offset += 1;
                return Some(RuntimeScalarRecipe::Swap {
                    slot: self.slot,
                    entity_indices: [left_entity_index, right_entity_index],
                });
            }
            self.left_offset += 1;
            self.right_entities.clear();
            self.right_offset = 0;
            self.source_loaded = false;
        }
        None
    }
}

#[derive(Clone, Copy)]
enum NearbyOrientation {
    StaticCanonical,
    DynamicDirectional,
}

fn rank_nearby_entities<S>(
    solution: &S,
    left_entity_index: usize,
    cursor: &NearbySwapCursor<'_, S>,
    scan: &mut Scan<impl Observe>,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
{
    let NearbySwapCursor {
        slot,
        entity_count,
        max_nearby,
        orientation,
        context,
        ..
    } = *cursor;
    if max_nearby == 0 {
        return Some(Vec::new());
    }
    let left_value = scan.read(|| slot.current_value(solution, left_entity_index))?;
    let mut selected = NearbyTopK::new(max_nearby);
    let mut order = 0usize;
    let mut visit = |right_entity_index, scan: &mut Scan<_>| {
        scan.probe()?;
        let source_order = order;
        order += 1;
        let allowed_orientation = match orientation {
            NearbyOrientation::StaticCanonical => right_entity_index > left_entity_index,
            NearbyOrientation::DynamicDirectional => right_entity_index != left_entity_index,
        };
        if !allowed_orientation || right_entity_index >= entity_count {
            return Some(());
        }
        let right_value = scan.read(|| slot.current_value(solution, right_entity_index))?;
        if left_value == right_value
            || !scan
                .read(|| slot.swap_destination_is_legal(solution, left_entity_index, right_value))?
            || !scan
                .read(|| slot.swap_destination_is_legal(solution, right_entity_index, left_value))?
        {
            return Some(());
        }
        scan.probe()?;
        selected.push(RankedNearbyCandidate {
            candidate: right_entity_index,
            distance: slot
                .nearby_entity_distance(solution, left_entity_index, right_entity_index)
                .unwrap_or(source_order as f64),
            order: source_order,
        });
        Some(())
    };
    scan.probe()?;
    let row_supplied =
        slot.visit_nearby_entity_candidates(solution, left_entity_index, entity_count, &mut |v| {
            let _ = visit(v, scan);
        });
    if !row_supplied {
        for right_entity_index in 0..entity_count {
            visit(right_entity_index, scan)?;
        }
    }
    scan.check()?;
    let mut entities = selected.finish();
    context.apply_selection_order(
        &mut entities,
        NEARBY_SWAP_TARGET_SALT ^ left_entity_index as u64 ^ slot_identity(slot),
    );
    Some(entities)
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
