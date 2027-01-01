use super::{Observe, Scan};
use solverforge_core::domain::PlanningSolution;

use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::heuristic::selector::entity::EntityReference;
use crate::heuristic::selector::move_selector::MoveStreamContext;
use crate::heuristic::selector::pillar::SubPillarConfig;
use crate::heuristic::selector::pillar_support::{
    collect_pillar_groups, intersect_legal_values_for_pillar, PillarGroup,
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

fn collect_groups<S>(
    slot: ScalarSlotRef<'_, S>,
    solution: &S,
    minimum_size: usize,
    maximum_size: usize,
    scan: &mut Scan<impl Observe>,
) -> Option<Vec<PillarGroup<usize>>>
where
    S: PlanningSolution,
{
    let descriptor_index = slot.descriptor_index();
    let groups = collect_pillar_groups(
        (0..slot.entity_count(solution)).map_while(|entity_index| {
            scan.probe()?;
            Some((
                EntityReference::new(descriptor_index, entity_index),
                slot.current_value(solution, entity_index),
            ))
        }),
        &sub_pillar_config(minimum_size, maximum_size),
    );
    scan.check()?;
    Some(groups)
}

struct PillarChangeInput {
    entity_indices: Vec<usize>,
    shared_value: usize,
}

/// Streams pillar-change inputs. The first pull collects the pure group
/// snapshot and fixes the seeded input order; a reached input visits its
/// legal values into reusable scratch at entry, shuffles them with the same
/// salt schedule, and yields owned recipes. Enumerated inputs, values, and
/// orders are identical to the historical eager collection.
pub(super) struct PillarChangeCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    inputs: Vec<PillarChangeInput>,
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
        )?
        .into_iter()
        .map(|group| PillarChangeInput {
            entity_indices: group
                .pillar
                .iter()
                .map(|entity| entity.entity_index)
                .collect(),
            shared_value: group.shared_value,
        })
        .collect::<Vec<_>>();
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
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        let value = self.next_value(solution, scan)?;
        let input = &mut self.inputs[self.input_offset];
        // The outer store can retain earlier values past cursor destruction.
        // The last destination can always take the original allocation.
        let entity_indices = if self.value_offset == self.current_values.len() {
            std::mem::take(&mut input.entity_indices)
        } else {
            input.entity_indices.clone()
        };
        Some(RuntimeScalarRecipe::PillarChange {
            slot: self.slot,
            entity_indices,
            to_value: Some(value),
        })
    }

    pub(super) fn next_value(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<usize> {
        while self.input_offset < self.inputs.len() {
            if self.value_offset == 0 && self.current_values.is_empty() {
                let input = &self.inputs[self.input_offset];
                intersect_legal_values_for_pillar(
                    &input.entity_indices,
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
                self.current_values
                    .retain(|value| *value != input.shared_value);
                let offset = self.input_offset;
                self.context.apply_selection_order(
                    &mut self.current_values,
                    0x5CA1_A2C0_711A_0002
                        ^ self.identity
                        ^ (offset as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
                );
                if self.current_values.is_empty() {
                    self.input_offset += 1;
                    continue;
                }
            }
            let Some(&value) = self.current_values.get(self.value_offset) else {
                self.input_offset += 1;
                self.value_offset = 0;
                self.current_values.clear();
                continue;
            };
            self.value_offset += 1;
            return Some(value);
        }
        None
    }
}

/// Streams compatible pillar pairs. The first pull collects the pure group
/// snapshot, materializes the pair-order grid (small owned `(left, right)`
/// index tuples), and applies the same seeded order shuffle to that grid;
/// the compatibility callbacks then run at pull time in shuffled grid
/// order. Yielded pairs are identical to the eager walk; the per-open
/// collector of full index vecs is gone.
pub(super) struct PillarSwapCursor<'a, S> {
    slot: ScalarSlotRef<'a, S>,
    groups: Vec<PillarGroup<usize>>,
    pair_grid: Vec<(usize, usize)>,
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
        let mut pair_grid = (0..groups.len())
            .flat_map(|left_offset| {
                (left_offset + 1..groups.len()).map(move |right_offset| (left_offset, right_offset))
            })
            .map(|pair| scan.read(|| pair))
            .collect::<Option<Vec<_>>>()?;
        context.apply_selection_order(&mut pair_grid, 0x5CA1_A2C0_711A_0003 ^ identity);
        Some(Self {
            slot,
            groups,
            pair_grid,
            grid_offset: 0,
        })
    }

    pub(super) fn next_recipe(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<RuntimeScalarRecipe<'a, S>> {
        let (left_offset, right_offset) = self.next_pair(solution, scan)?;
        let left = &self.groups[left_offset];
        let right = &self.groups[right_offset];
        let entity_indices = left
            .pillar
            .iter()
            .chain(right.pillar.iter())
            .map(|entity| entity.entity_index)
            .collect();
        Some(RuntimeScalarRecipe::PillarSwap {
            slot: self.slot,
            entity_indices,
            split: left.pillar.size(),
        })
    }

    pub(super) fn next_pair(
        &mut self,
        solution: &S,
        scan: &mut Scan<impl Observe>,
    ) -> Option<(usize, usize)> {
        while self.grid_offset < self.pair_grid.len() {
            let (left_offset, right_offset) = self.pair_grid[self.grid_offset];
            scan.probe()?;
            let left = &self.groups[left_offset];
            let right = &self.groups[right_offset];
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
    left: &PillarGroup<usize>,
    right: &PillarGroup<usize>,
    scan: &mut Scan<impl Observe>,
) -> Option<bool>
where
    S: PlanningSolution,
{
    for (group, value) in [(left, right.shared_value), (right, left.shared_value)] {
        for entity in group.pillar.iter() {
            if !scan.read(|| {
                slot.swap_destination_is_legal(solution, entity.entity_index, Some(value))
            })? {
                return Some(false);
            }
        }
    }
    Some(true)
}
