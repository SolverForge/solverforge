use super::super::super::recreate_scope::recreates_nearby;
use super::*;
use crate::heuristic::r#move::list_kernel::RECREATE_NEARBY_OWNERS;
use crate::heuristic::selector::move_selector::SearchBias;

mod entities;
use entities::{entity_lengths, generated_length, selected_entities};

impl RuntimeListNeighborhoodSpec {
    pub(in super::super) fn uses_route_graph(self) -> bool {
        !matches!(
            self,
            Self::Ruin { .. } | Self::GroupChange { .. } | Self::GroupSwap | Self::KOpt { .. }
        )
    }
}

pub(super) fn open_ruin<'a, S, V, DM, IDM>(
    spec: RuntimeListNeighborhoodSpec,
    move_access: RuntimeListSlot<'a, S, V, DM, IDM>,
    solution: &S,
    is_pinned: impl Fn(usize) -> bool,
    context: MoveStreamContext,
    seed: u64,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<RuntimeListSlotCursor<'a, S, V, DM, IDM>>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let slot = &move_access;
    let RuntimeListNeighborhoodSpec::Ruin {
        min_ruin_count,
        max_ruin_count,
        moves_per_step,
        max_source_list_len,
        skip_empty_destinations,
        source,
        bounds,
    } = spec
    else {
        unreachable!("only ruin specs draw seeds")
    };
    let source_pool = runtime_ruin_source_pool(
        slot,
        solution,
        max_source_list_len,
        matches!(source, RuinSourceShape::Contiguous { .. }).then_some(&is_pinned),
        work,
    )?;
    if let RuinSourceShape::Contiguous { max_routes } = source {
        let max_routes = usize::from(max_routes.get());
        let rng = SmallRng::seed_from_u64(seed);
        let probe = RuntimeRuinProbe::new(*slot);
        if let Some(emitter) = runtime_grouped_ruin_emitter(
            move_access,
            solution,
            skip_empty_destinations,
            bounds,
            work,
        )
        .ok()?
        {
            return Some(RuntimeListSlotCursor::ContiguousGroupRuin(
                ContiguousRuinCursor::new(
                    emitter,
                    probe,
                    rng,
                    source_pool,
                    moves_per_step,
                    min_ruin_count,
                    max_ruin_count,
                    max_routes,
                ),
            ));
        }
        return Some(RuntimeListSlotCursor::ContiguousRuin(
            ContiguousRuinCursor::new(
                RuntimeListEmitter::for_ruin(move_access, skip_empty_destinations),
                probe,
                rng,
                source_pool,
                moves_per_step,
                min_ruin_count,
                max_ruin_count,
                max_routes,
            ),
        ));
    }
    let grouped =
        runtime_grouped_ruin_emitter(move_access, solution, skip_empty_destinations, bounds, work)
            .ok()?;
    let (chain, elimination) = if context.adaptive_defaults {
        (
            chain_sources(slot, solution, &is_pinned, context, grouped.as_ref(), work).ok()?,
            elimination_source(
                slot,
                solution,
                &is_pinned,
                context,
                max_ruin_count,
                grouped.as_ref(),
                work,
            )
            .ok()?,
        )
    } else {
        (None, None)
    };
    if let Some(emitter) = grouped {
        return Some(RuntimeListSlotCursor::GroupRuin(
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
        ));
    }
    let mut regional = context.adaptive_defaults
        && context.step_index() % 4 == 3
        && matches!(context.bias, SearchBias::Broaden | SearchBias::Escape)
        && max_ruin_count >= 3
        && recreates_nearby(slot)
        && !slot.ownership_policy().is_explicit();
    if regional && S::HAS_PINNED_ENTITIES {
        for e in 0..ListAccess::entity_count(slot, solution) {
            if work.stopped() {
                return None;
            }
            if is_pinned(e) {
                regional = false;
                break;
            }
        }
    }
    let mut emitter = RuntimeListEmitter::for_ruin(move_access, skip_empty_destinations);
    if S::HAS_PINNED_ENTITIES
        && context.escape()
        && work.ledger().is_some_and(|ledger| ledger.extended_escape)
        && recreates_nearby(slot)
        && !slot.ownership_policy().is_explicit()
    {
        let count = ListAccess::entity_count(slot, solution);
        if count > RECREATE_NEARBY_OWNERS {
            let outside = count - RECREATE_NEARBY_OWNERS;
            emitter.escape_rank = u16::try_from(context.step_index() % outside as u64).ok();
        }
    }
    Some(RuntimeListSlotCursor::Ruin(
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
        .with_regional(regional.then_some(seed))
        .with_repartition(regional && context.escape() && context.step_index() % 16 == 15)
        .with_escape(context.escape()),
    ))
}

pub(in super::super) fn open_slot_cursor<'a, S, V, DM, IDM>(
    spec: RuntimeListNeighborhoodSpec,
    move_access: RuntimeListSlot<'a, S, V, DM, IDM>,
    solution: &S,
    context: MoveStreamContext,
    kopt_patterns: &'a [KOptReconnection],
    precedence_route_graph: Option<
        crate::heuristic::selector::precedence_route::PrecedenceRouteGraph,
    >,
    durations: Option<Vec<i64>>,
) -> RuntimeListSlotCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let slot = &move_access;
    let descriptor_index = slot.descriptor_index();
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
                    RuntimeListEmitter::new(move_access, false),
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
                    RuntimeListEmitter::new(move_access, false),
                    RuntimeNearbyProbe::new(*slot, solution),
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
                    RuntimeListEmitter::new(move_access, false),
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
                    RuntimeListEmitter::new(move_access, false),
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
            let (Some(durations), Some(graph)) = (durations, precedence_route_graph) else {
                return RuntimeListSlotCursor::Empty;
            };
            RuntimeListSlotCursor::Precedence(PrecedenceCursor::new(
                crate::heuristic::selector::list_kernel::critical_analysis_from_graph(
                    durations, graph,
                ),
                context,
                RuntimeListEmitter::new(move_access, false),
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
                    RuntimeListEmitter::new(move_access, false),
                    RuntimeNearbyProbe::new(*slot, solution),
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
                    RuntimeListEmitter::new(move_access, false),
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
                    RuntimeListEmitter::new(move_access, false),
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
                    RuntimeListEmitter::new(move_access, false),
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
                RuntimeListSlot::Static { slot, .. } => entity_lengths(*slot, solution),
                RuntimeListSlot::Dynamic(slot) => entity_lengths(&**slot, solution),
            };
            RuntimeListSlotCursor::KOpt(KOptCursor::new(
                RuntimeListEmitter::new(move_access, false),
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
                RuntimeListSlot::Static { slot, .. } => entity_lengths(*slot, solution),
                RuntimeListSlot::Dynamic(slot) => entity_lengths(&**slot, solution),
            };
            RuntimeListSlotCursor::NearbyKOpt(NearbyKOptCursor::new(
                RuntimeListEmitter::new(move_access, false),
                RuntimeKOptProbe::new(*slot),
                entities,
                k,
                min_segment_len,
                max_nearby,
                kopt_patterns,
                context,
                descriptor_index,
            ))
        }
        RuntimeListNeighborhoodSpec::Ruin { .. } => unreachable!("ruin opens with its own seed"),
        RuntimeListNeighborhoodSpec::GroupChange { .. }
        | RuntimeListNeighborhoodSpec::GroupSwap => unreachable!("groups open under scan control"),
    }
}
