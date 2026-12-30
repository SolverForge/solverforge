use super::*;

pub(super) fn selected_entities<S, V, DM, IDM>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    solution: &S,
    context: MoveStreamContext,
    rotation_salt: Option<u64>,
) -> (Vec<usize>, Vec<usize>)
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    match slot {
        RuntimeListSlot::Static { slot, .. } if slot.generated.is_some() => {
            let descriptor = slot.descriptor_index;
            selected_native(
                solution.generated_list_owner_count(descriptor),
                context,
                rotation_salt,
                |entity| generated_length(solution, descriptor, entity),
            )
        }
        RuntimeListSlot::Static { slot, .. } => selected_native(
            slot.entity_count(solution),
            context,
            rotation_salt,
            |entity| slot.list_len(solution, entity),
        ),
        RuntimeListSlot::Dynamic(slot) => selected_native(
            ListAccess::entity_count(&**slot, solution),
            context,
            rotation_salt,
            |entity| ListAccess::list_len(&**slot, solution, entity),
        ),
    }
}

pub(super) fn entity_lengths<S>(slot: &impl ListAccess<S>, solution: &S) -> Vec<(usize, usize)> {
    (0..slot.entity_count(solution))
        .map(|entity| (entity, slot.list_len(solution, entity)))
        .collect()
}

pub(super) fn generated_length<S: PlanningSolution>(
    solution: &S,
    descriptor: usize,
    entity: usize,
) -> usize {
    solution
        .generated_list(descriptor, entity)
        .map_or(0, <[usize]>::len)
}

fn selected_native(
    entity_count: usize,
    context: MoveStreamContext,
    rotation_salt: Option<u64>,
    list_len: impl Fn(usize) -> usize,
) -> (Vec<usize>, Vec<usize>) {
    let entities: Vec<usize> = match rotation_salt {
        Some(salt) => {
            let permutation = context.source_permutation(entity_count, salt);
            (0..entity_count)
                .map(|offset| permutation.index(offset))
                .collect()
        }
        None => (0..entity_count).collect(),
    };
    let route_lens = entities.iter().map(|&entity| list_len(entity)).collect();
    (entities, route_lens)
}
