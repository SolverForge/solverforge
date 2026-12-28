use super::*;
use crate::list_groups::member_gap;

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn open_slot_cursor<'a, S, V, DM, IDM>(
    spec: RuntimeListNeighborhoodSpec,
    slot: &'a RuntimeListSlot<S, V, DM, IDM>,
    move_access: &'a super::super::super::move_access::RuntimeListMoveAccess<S, V>,
    solution: &S,
    is_pinned: impl Fn(usize) -> bool,
    context: MoveStreamContext,
    kopt_patterns: &'a [KOptReconnection],
    ruin_seed: Option<u64>,
) -> RuntimeListSlotCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let descriptor_index = slot.descriptor_index();
    let precedence_route_graph = runtime_precedence_graph(slot, solution);
    // Only list-change has a public dynamic selector. Its
    // salt profile is preserved below. Dynamic bindings for the other list
    // families are newly exposed by this compiled leaf and intentionally use
    // the documented canonical shared-cursor profile, not a fallback path.
    match spec {
        RuntimeListNeighborhoodSpec::Change => {
            // The one shared cursor carries the dynamic change stream
            // profile as data. Every other operation remains a single common
            // implementation; this only preserves the already-public seeded
            // order of DynamicListChangeMoveSelector.
            let salts = match slot {
                RuntimeListSlot::Static { .. } => STATIC_CHANGE_SALTS,
                RuntimeListSlot::Dynamic(_) => DYNAMIC_CHANGE_SALTS,
            };
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(salts.entity ^ descriptor_index as u64),
            );
            let owners = runtime_selected_owners(slot, solution, &entities, &route_lens);
            RuntimeListSlotCursor::Change(
                ChangeCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    entities,
                    route_lens,
                    context,
                    salts,
                    owners,
                    descriptor_index,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::NearbyChange { max_nearby } => {
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(STATIC_NEARBY_CHANGE_ENTITY_SALT ^ descriptor_index as u64),
            );
            let owners = runtime_selected_owners(slot, solution, &entities, &route_lens);
            let entity_count = ListAccess::entity_count(slot, solution);
            RuntimeListSlotCursor::NearbyChange(
                NearbyChangeCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    RuntimeNearbyProbe::new(slot, solution),
                    entities,
                    route_lens,
                    entity_count,
                    context,
                    owners.is_fixed_to_current(),
                    max_nearby,
                    descriptor_index,
                    STATIC_NEARBY_CHANGE_SOURCE_SALT,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::Swap => {
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(STATIC_SWAP_SALTS.entity ^ descriptor_index as u64),
            );
            let owners = runtime_selected_owners(slot, solution, &entities, &route_lens);
            RuntimeListSlotCursor::Swap(
                SwapCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    entities,
                    route_lens,
                    context,
                    STATIC_SWAP_SALTS,
                    owners,
                    descriptor_index,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::Permute {
            min_window_size,
            max_window_size,
        } => {
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(0x91D7_9E8A_0000_0001 ^ descriptor_index as u64),
            );
            let owners = runtime_selected_owners(slot, solution, &entities, &route_lens);
            RuntimeListSlotCursor::Permute(
                PermuteCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    entities,
                    route_lens,
                    context,
                    min_window_size,
                    max_window_size,
                    owners,
                    descriptor_index,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::Precedence => {
            let Some(analysis) = runtime_precedence_analysis(
                slot,
                solution,
                precedence_route_graph,
                context.adaptive_defaults && context.step_index().is_multiple_of(2),
            ) else {
                return RuntimeListSlotCursor::Empty;
            };
            RuntimeListSlotCursor::Precedence(PrecedenceCursor::new(
                analysis,
                context,
                RuntimeListEmitter::new(slot, move_access, false),
                descriptor_index,
            ))
        }
        RuntimeListNeighborhoodSpec::NearbySwap { max_nearby } => {
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(STATIC_NEARBY_SWAP_ENTITY_SALT ^ descriptor_index as u64),
            );
            let owners = runtime_selected_owners(slot, solution, &entities, &route_lens);
            let entity_count = ListAccess::entity_count(slot, solution);
            RuntimeListSlotCursor::NearbySwap(
                NearbySwapCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    RuntimeNearbyProbe::new(slot, solution),
                    entities,
                    route_lens,
                    entity_count,
                    context,
                    owners.is_fixed_to_current(),
                    max_nearby,
                    descriptor_index,
                    STATIC_NEARBY_SWAP_SOURCE_SALT,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::SublistChange {
            min_sublist_size,
            max_sublist_size,
        } => {
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(STATIC_SUBLIST_CHANGE_SALTS.entity ^ descriptor_index as u64),
            );
            let owners = runtime_selected_owners(slot, solution, &entities, &route_lens);
            RuntimeListSlotCursor::SublistChange(
                SublistChangeCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    entities,
                    route_lens,
                    context,
                    STATIC_SUBLIST_CHANGE_SALTS,
                    min_sublist_size,
                    max_sublist_size,
                    owners,
                    descriptor_index,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::SublistSwap {
            min_sublist_size,
            max_sublist_size,
        } => {
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(STATIC_SUBLIST_SWAP_ENTITY_SALT ^ descriptor_index as u64),
            );
            let owners = runtime_selected_owners(slot, solution, &entities, &route_lens);
            RuntimeListSlotCursor::SublistSwap(
                SublistSwapCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    entities,
                    route_lens,
                    context,
                    min_sublist_size,
                    max_sublist_size,
                    owners,
                    descriptor_index,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::Reverse => {
            let (entities, route_lens) = selected_entities(
                slot,
                solution,
                context,
                Some(STATIC_REVERSE_ENTITY_SALT ^ descriptor_index as u64),
            );
            RuntimeListSlotCursor::Reverse(
                ReverseCursor::new(
                    RuntimeListEmitter::new(slot, move_access, false),
                    entities,
                    route_lens,
                    context,
                    descriptor_index,
                )
                .with_precedence_route_graph(precedence_route_graph),
            )
        }
        RuntimeListNeighborhoodSpec::KOpt {
            k,
            min_segment_len,
            max_nearby: 0,
        } => {
            let entities = match slot {
                RuntimeListSlot::Static { slot, .. } if slot.generated.is_some() => {
                    let descriptor = slot.descriptor_index;
                    (0..solution.generated_list_owner_count(descriptor))
                        .map(|entity| (entity, generated_length(solution, descriptor, entity)))
                        .collect()
                }
                RuntimeListSlot::Static { slot, .. } => entity_lengths(slot, solution),
                RuntimeListSlot::Dynamic(slot) => entity_lengths(&**slot, solution),
            };
            RuntimeListSlotCursor::KOpt(KOptCursor::new(
                RuntimeListEmitter::new(slot, move_access, false),
                entities,
                k,
                min_segment_len,
                kopt_patterns,
                context,
                descriptor_index,
            ))
        }
        RuntimeListNeighborhoodSpec::KOpt {
            k,
            min_segment_len,
            max_nearby,
        } => {
            let entities = match slot {
                RuntimeListSlot::Static { slot, .. } if slot.generated.is_some() => {
                    let descriptor = slot.descriptor_index;
                    (0..solution.generated_list_owner_count(descriptor))
                        .map(|entity| (entity, generated_length(solution, descriptor, entity)))
                        .collect()
                }
                RuntimeListSlot::Static { slot, .. } => entity_lengths(slot, solution),
                RuntimeListSlot::Dynamic(slot) => entity_lengths(&**slot, solution),
            };
            RuntimeListSlotCursor::NearbyKOpt(NearbyKOptCursor::new(
                RuntimeListEmitter::new(slot, move_access, false),
                RuntimeKOptProbe::new(slot),
                entities,
                k,
                min_segment_len,
                max_nearby,
                kopt_patterns,
                context,
                descriptor_index,
            ))
        }
        RuntimeListNeighborhoodSpec::Ruin {
            min_ruin_count,
            max_ruin_count,
            moves_per_step,
            max_source_list_len,
            skip_empty_destinations,
            source,
            bounds,
        } => {
            let Some(seed) = ruin_seed else {
                return RuntimeListSlotCursor::Empty;
            };
            let source_pool = runtime_ruin_source_pool(
                slot,
                solution,
                max_source_list_len,
                matches!(source, RuinSourceShape::Contiguous { .. }).then_some(&is_pinned),
            );
            if let RuinSourceShape::Contiguous { max_routes } = source {
                let max_routes = usize::from(max_routes.get());
                let rng = SmallRng::seed_from_u64(seed);
                let probe = RuntimeRuinProbe::new(slot);
                if let Some(emitter) = runtime_grouped_ruin_emitter(
                    slot,
                    move_access,
                    solution,
                    skip_empty_destinations,
                    bounds,
                ) {
                    return RuntimeListSlotCursor::ContiguousGroupRuin(ContiguousRuinCursor::new(
                        emitter,
                        probe,
                        rng,
                        source_pool,
                        moves_per_step,
                        min_ruin_count,
                        max_ruin_count,
                        max_routes,
                    ));
                }
                return RuntimeListSlotCursor::ContiguousRuin(ContiguousRuinCursor::new(
                    RuntimeListEmitter::for_ruin(slot, move_access, skip_empty_destinations),
                    probe,
                    rng,
                    source_pool,
                    moves_per_step,
                    min_ruin_count,
                    max_ruin_count,
                    max_routes,
                ));
            }
            let grouped = runtime_grouped_ruin_emitter(
                slot,
                move_access,
                solution,
                skip_empty_destinations,
                bounds,
            );
            let chain = context
                .adaptive_defaults
                .then(|| {
                    chain_sources(
                        slot,
                        solution,
                        &is_pinned,
                        context.step_index(),
                        grouped.as_ref(),
                    )
                })
                .flatten();
            let elimination = if context.adaptive_defaults {
                elimination_source(
                    slot,
                    solution,
                    &is_pinned,
                    context.step_index(),
                    max_ruin_count,
                    context.bias,
                )
            } else {
                None
            };
            if let Some(emitter) = grouped {
                return RuntimeListSlotCursor::GroupRuin(
                    RuinCursor::new(
                        emitter,
                        SmallRng::seed_from_u64(seed),
                        source_pool,
                        moves_per_step,
                        min_ruin_count,
                        max_ruin_count,
                    )
                    .with_elimination(elimination)
                    .with_chain(chain)
                    .with_escape(context.escape()),
                );
            }
            RuntimeListSlotCursor::Ruin(
                RuinCursor::new(
                    RuntimeListEmitter::for_ruin(slot, move_access, skip_empty_destinations),
                    SmallRng::seed_from_u64(seed),
                    source_pool,
                    moves_per_step,
                    min_ruin_count,
                    max_ruin_count,
                )
                .with_elimination(elimination)
                .with_chain(chain)
                .with_escape(context.escape()),
            )
        }
        RuntimeListNeighborhoodSpec::GroupChange {
            max_member_distance,
        } => {
            let entity_lens = (0..ListAccess::entity_count(slot, solution))
                .map(|entity| ListAccess::list_len(slot, solution, entity))
                .collect();
            RuntimeListSlotCursor::GroupChange(GroupChangeCursor::new(
                RuntimeListEmitter::new(slot, move_access, false),
                runtime_group_snapshots(slot, solution),
                entity_lens,
                context,
                max_member_distance.map(member_gap),
                descriptor_index,
            ))
        }
        RuntimeListNeighborhoodSpec::GroupSwap => {
            RuntimeListSlotCursor::GroupSwap(GroupSwapCursor::new(
                RuntimeListEmitter::new(slot, move_access, false),
                runtime_group_snapshots(slot, solution),
                context,
                descriptor_index,
            ))
        }
    }
}

fn selected_entities<S, V, DM, IDM>(
    slot: &RuntimeListSlot<S, V, DM, IDM>,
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

fn entity_lengths<S>(slot: &impl ListAccess<S>, solution: &S) -> Vec<(usize, usize)> {
    (0..slot.entity_count(solution))
        .map(|entity| (entity, slot.list_len(solution, entity)))
        .collect()
}

fn generated_length<S: PlanningSolution>(solution: &S, descriptor: usize, entity: usize) -> usize {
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
