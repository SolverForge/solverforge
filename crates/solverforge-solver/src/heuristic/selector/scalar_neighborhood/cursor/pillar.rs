use super::{Observe, Scan, SnapshotWriter};
use solverforge_core::domain::PlanningSolution;

use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::pillar::SubPillarConfig;
use crate::heuristic::selector::pillar_support::{
    collect_pillar_groups, intersect_legal_values_for_pillar, ChangeRows, PillarGroups, PillarRows,
    SwapRows,
};

use super::super::spec::RuntimeScalarRecipe;

#[cfg(test)]
#[path = "../tests/pillar.rs"]
mod tests;

fn sub_pillar_config(minimum_size: usize, maximum_size: usize) -> SubPillarConfig {
    if minimum_size == 0 || maximum_size == 0 {
        SubPillarConfig::none()
    } else {
        let minimum_size = minimum_size.max(2);
        SubPillarConfig {
            enabled: true,
            minimum_size,
            maximum_size: maximum_size.max(minimum_size),
        }
    }
}

fn collect_groups<'a, S>(
    slot: ScalarSlotRef<'_, S>,
    solution: &S,
    minimum_size: usize,
    maximum_size: usize,
    scan: &mut Scan<impl Observe>,
) -> Option<PillarGroups<'a, usize>>
where
    S: PlanningSolution,
{
    let groups = collect_pillar_groups(
        (0..slot.entity_count(solution)).map_while(|entity_index| {
            scan.probe()?;
            Some((entity_index, slot.current_value(solution, entity_index)))
        }),
        &sub_pillar_config(minimum_size, maximum_size),
    );
    scan.check()?;
    Some(groups)
}

/// Streams pillar-change inputs. The first pull collects the pure group
/// snapshot and fixes the seeded input order; a reached input visits its
/// legal values into reusable scratch at entry and indexes the original
/// intersection by seeded draw without permuting or copying it.
pub(super) struct PillarChangeCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    inputs: PillarGroups<'a, usize>,
    current_values: Vec<usize>,
    legal_value_scratch: Vec<usize>,
    value_candidate_limit: Option<usize>,
    context: MoveStreamContext,
    identity: u64,
    input_offset: usize,
    value_offset: usize,
}

impl<'a, S> PillarChangeCursor<'a, S>
where
    S: PlanningSolution,
{
    pub(super) fn new(
        slot: ScalarSlotRef<'a, S>,
        solution: &S,
        context: MoveStreamContext,
        minimum_sub_pillar_size: usize,
        maximum_sub_pillar_size: usize,
        value_candidate_limit: Option<usize>,
        scan: &mut Scan<impl Observe>,
    ) -> Option<Self> {
        let identity = super::slot_identity(slot);
        let inputs = collect_groups(
            slot,
            solution,
            minimum_sub_pillar_size,
            maximum_sub_pillar_size,
            scan,
        )?;
        Some(Self {
            slot,
            inputs,
            current_values: Vec::new(),
            legal_value_scratch: Vec::new(),
            value_candidate_limit,
            context,
            identity,
            input_offset: 0,
            value_offset: 0,
        })
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
        snapshots: &mut SnapshotWriter<'a, PillarRows<usize>>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        let value = self.next_value_with(solution, scan, Some(snapshots))?;
        let exclusive = if self.current_values.len() == 1 {
            self.inputs.take_full_pillar(self.input_offset)
        } else {
            None
        };
        let entity_indices = match exclusive {
            Some(rows) => ChangeRows::exclusive(rows),
            None => self.inputs.freeze_change(snapshots, self.input_offset),
        };
        Some(RuntimeScalarRecipe::PillarChange {
            slot: self.slot,
            entity_indices,
            to_value: value,
        })
    }

    pub(super) fn next_value(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<usize> {
        self.next_value_with(solution, scan, None)
    }

    fn next_value_with(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
        snapshots: Option<&SnapshotWriter<'a, PillarRows<usize>>>,
    ) -> Option<usize> {
        let inputs = self.inputs.view(snapshots);
        while self.input_offset < inputs.len() {
            if self.value_offset == 0 && self.current_values.is_empty() {
                let (shared_value, rows) = inputs.get(self.input_offset);
                intersect_legal_values_for_pillar(
                    rows,
                    |entity, values| {
                        if scan
                            .domain(
                                self.slot,
                                solution,
                                entity,
                                self.value_candidate_limit,
                                |v| values.push(v),
                            )
                            .is_none()
                        {
                            values.clear();
                        }
                    },
                    &mut self.current_values,
                    &mut self.legal_value_scratch,
                );
                if scan.check().is_none() {
                    self.current_values.clear();
                    return None;
                }
                self.current_values.retain(|value| value != shared_value);
                if self.current_values.is_empty() {
                    self.input_offset += 1;
                    continue;
                }
            }
            if self.value_offset == self.current_values.len() {
                self.input_offset += 1;
                self.value_offset = 0;
                self.current_values.clear();
                continue;
            }
            let index = self.context.selection_index(
                self.value_offset,
                self.current_values.len(),
                0x5CA1_A2C0_711A_0002
                    ^ self.identity
                    ^ (self.input_offset as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            );
            self.value_offset += 1;
            return Some(self.current_values[index]);
        }
        None
    }
}

/// Decode the canonical upper triangle from its short end. The final row
/// has one pair, the previous row two, and so on. Use wide intermediates
/// so even a pair count near usize::MAX can be addressed exactly.
fn pillar_pair(groups: usize, reverse: usize) -> (usize, usize) {
    let distance = reverse as u128;
    let row = ((8 * distance + 1).isqrt() - 1) / 2;
    let offset = distance - row * (row + 1) / 2;
    (groups - 2 - row as usize, groups - 1 - offset as usize)
}

/// Resolve just the reached pair, including repeated random draws. No
/// quadratic grid is opened or charged before the first compatibility test.
pub(super) struct PillarSwapCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    groups: PillarGroups<'a, usize>,
    context: MoveStreamContext,
    salt: u64,
    pair_count: usize,
    grid_offset: usize,
}

impl<'a, S> PillarSwapCursor<'a, S>
where
    S: PlanningSolution,
{
    pub(super) fn new(
        slot: ScalarSlotRef<'a, S>,
        solution: &S,
        context: MoveStreamContext,
        minimum_sub_pillar_size: usize,
        maximum_sub_pillar_size: usize,
        scan: &mut Scan<impl Observe>,
    ) -> Option<Self> {
        let identity = super::slot_identity(slot);
        let groups = collect_groups(
            slot,
            solution,
            minimum_sub_pillar_size,
            maximum_sub_pillar_size,
            scan,
        )?;
        let n = groups.len() as u128;
        let pair_count = usize::try_from(n * n.saturating_sub(1) / 2)
            .expect("pillar pair count exceeds addressable range");
        Some(Self {
            slot,
            groups,
            context,
            salt: 0x5CA1_A2C0_711A_0003 ^ identity,
            pair_count,
            grid_offset: 0,
        })
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
        snapshots: &mut SnapshotWriter<'a, PillarRows<usize>>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        let (left_offset, right_offset) = self.next_pair_with(solution, scan, Some(snapshots))?;
        let rows = match self.groups.take_only_pair() {
            Some(rows) => SwapRows::exclusive(rows),
            None => self
                .groups
                .freeze_swap(snapshots, [left_offset, right_offset]),
        };
        Some(RuntimeScalarRecipe::PillarSwap {
            slot: self.slot,
            rows,
        })
    }

    pub(super) fn next_pair(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<(usize, usize)> {
        self.next_pair_with(solution, scan, None)
    }

    fn next_pair_with(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
        snapshots: Option<&SnapshotWriter<'a, PillarRows<usize>>>,
    ) -> Option<(usize, usize)> {
        let groups = self.groups.view(snapshots);
        while self.grid_offset < self.pair_count {
            scan.probe()?;
            let rank = self
                .context
                .selection_index(self.grid_offset, self.pair_count, self.salt);
            let (left_offset, right_offset) = pillar_pair(groups.len(), self.pair_count - 1 - rank);
            let left = groups.get(left_offset);
            let right = groups.get(right_offset);
            let compatible = groups_are_swap_compatible(self.slot, solution, left, right, scan)?;
            scan.check()?;
            self.grid_offset += 1;
            if !compatible {
                continue;
            }
            return Some((left_offset, right_offset));
        }
        None
    }
}

fn groups_are_swap_compatible<S>(
    slot: ScalarSlotRef<'_, S>,
    solution: &S,
    (left_value, left): (&usize, &[usize]),
    (right_value, right): (&usize, &[usize]),
    scan: &mut Scan<impl Observe>,
) -> Option<bool>
where
    S: PlanningSolution,
{
    for (group, value) in [(left, *right_value), (right, *left_value)] {
        for &entity in group {
            if !scan.read(|| slot.swap_destination_is_legal(solution, entity, Some(value)))? {
                return Some(false);
            }
        }
    }
    Some(true)
}
