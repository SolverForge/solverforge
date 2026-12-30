//! The explicit list capability-policy table for omitted local search.

use solverforge_config::{
    KOptMoveSelectorConfig, ListChangeMoveConfig, ListGroupChangeMoveConfig,
    ListGroupSwapMoveConfig, ListPermuteMoveConfig, ListPrecedenceMoveConfig,
    ListReverseMoveConfig, ListRuinMoveSelectorConfig, ListSwapMoveConfig, MoveSelectorConfig,
    NearbyListChangeMoveConfig, NearbyListSwapMoveConfig, SelectionOrder, SublistChangeMoveConfig,
    SublistSwapMoveConfig, VariableTargetConfig,
};

use crate::builder::context::list_access::ListAccessCapability;
use crate::builder::RuntimeScalarSlotId;
use crate::list_groups::{DEFAULT_GROUP_MEMBER_DISTANCE, DEFAULT_GROUP_OWNERS};

use super::super::super::types::CompiledListSlot;
use super::super::{
    target_for, DefaultLocalSearchSelectorDeclaration, DefaultLocalSearchSelectorFamily,
    DefaultSelectorCapabilityPolicy,
};

const DEFAULT_LIST_NEARBY_LIMIT: usize = 20;

/// Typed and dynamic slots consume these rows in exactly this order. A named
/// reduced-capability row is legal only when it is a distinct selector with
/// its own immutable provenance.
const LIST_POLICY_TABLE: [DefaultListPolicyRule; 9] = [
    DefaultListPolicyRule::GroupPair,
    DefaultListPolicyRule::PrecedencePair,
    DefaultListPolicyRule::NearbyChange,
    DefaultListPolicyRule::NearbySwap,
    DefaultListPolicyRule::SublistChange,
    DefaultListPolicyRule::SublistSwap,
    DefaultListPolicyRule::Reverse,
    DefaultListPolicyRule::KOpt,
    DefaultListPolicyRule::Ruin,
];

#[derive(Clone, Copy, Debug)]
enum DefaultListPolicyRule {
    GroupPair,
    PrecedencePair,
    NearbyChange,
    NearbySwap,
    SublistChange,
    SublistSwap,
    Reverse,
    KOpt,
    Ruin,
}

pub(super) fn append_list_policy<S, V, DM, IDM>(
    list_slots: &[CompiledListSlot<S, V, DM, IDM>],
    declarations: &mut Vec<DefaultLocalSearchSelectorDeclaration>,
) {
    for rule in LIST_POLICY_TABLE {
        append_rule(rule, list_slots, declarations);
    }
}

fn append_rule<S, V, DM, IDM>(
    rule: DefaultListPolicyRule,
    list_slots: &[CompiledListSlot<S, V, DM, IDM>],
    declarations: &mut Vec<DefaultLocalSearchSelectorDeclaration>,
) {
    match rule {
        DefaultListPolicyRule::GroupPair => {
            for slot in list_slots
                .iter()
                .filter(|slot| slot.supports(ListAccessCapability::ElementGroups))
            {
                let target = target_for(&slot.identity());
                push_list(
                    declarations,
                    DefaultLocalSearchSelectorFamily::ListGroupChange,
                    DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                    MoveSelectorConfig::ListGroupChangeMoveSelector(ListGroupChangeMoveConfig {
                        selection_order: Some(SelectionOrder::Random),
                        target: target.clone(),
                        ..ListGroupChangeMoveConfig::default()
                    }),
                    vec![slot.identity()],
                );
                push_list(
                    declarations,
                    DefaultLocalSearchSelectorFamily::ListGroupSwap,
                    DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                    MoveSelectorConfig::ListGroupSwapMoveSelector(ListGroupSwapMoveConfig {
                        selection_order: Some(SelectionOrder::Random),
                        target,
                        ..ListGroupSwapMoveConfig::default()
                    }),
                    vec![slot.identity()],
                );
            }
        }
        DefaultListPolicyRule::PrecedencePair => {
            for slot in list_slots
                .iter()
                .filter(|slot| supports_precedence_moves(slot))
            {
                let target = target_for(&slot.identity());
                push_list(
                    declarations,
                    DefaultLocalSearchSelectorFamily::ListPrecedence,
                    DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                    MoveSelectorConfig::ListPrecedenceMoveSelector(ListPrecedenceMoveConfig {
                        selection_order: Some(SelectionOrder::Random),
                        selection_metric: None,
                        target: target.clone(),
                    }),
                    vec![slot.identity()],
                );
                push_list(
                    declarations,
                    DefaultLocalSearchSelectorFamily::ListPermute,
                    DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                    MoveSelectorConfig::ListPermuteMoveSelector(ListPermuteMoveConfig {
                        target,
                        ..ListPermuteMoveConfig::default()
                    }),
                    vec![slot.identity()],
                );
            }
        }
        DefaultListPolicyRule::NearbyChange => {
            push_list_for_slots(
                declarations,
                DefaultLocalSearchSelectorFamily::NearbyListChange,
                DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                |target| {
                    MoveSelectorConfig::NearbyListChangeMoveSelector(NearbyListChangeMoveConfig {
                        selection_order: Some(SelectionOrder::Random),
                        selection_metric: None,
                        max_nearby: DEFAULT_LIST_NEARBY_LIMIT,
                        target,
                    })
                },
                slot_ids_with(list_slots, &[ListAccessCapability::CrossPositionDistance]),
            );
            push_list_for_slots(
                declarations,
                DefaultLocalSearchSelectorFamily::PlainListChange,
                DefaultSelectorCapabilityPolicy::PlainListChangeWithoutCrossPositionDistance,
                |target| {
                    MoveSelectorConfig::ListChangeMoveSelector(ListChangeMoveConfig {
                        target,
                        ..ListChangeMoveConfig::default()
                    })
                },
                slot_ids_where(list_slots, |slot| {
                    !slot.supports(ListAccessCapability::CrossPositionDistance)
                }),
            );
        }
        DefaultListPolicyRule::NearbySwap => {
            push_list_for_slots(
                declarations,
                DefaultLocalSearchSelectorFamily::NearbyListSwap,
                DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                |target| {
                    MoveSelectorConfig::NearbyListSwapMoveSelector(NearbyListSwapMoveConfig {
                        selection_order: Some(SelectionOrder::Random),
                        selection_metric: None,
                        max_nearby: DEFAULT_LIST_NEARBY_LIMIT,
                        target,
                    })
                },
                slot_ids_with(
                    list_slots,
                    &[
                        ListAccessCapability::CrossPositionDistance,
                        ListAccessCapability::Set,
                    ],
                ),
            );
            push_list_for_slots(
                declarations,
                DefaultLocalSearchSelectorFamily::PlainListSwap,
                DefaultSelectorCapabilityPolicy::PlainListSwapWithoutCrossPositionDistance,
                |target| {
                    MoveSelectorConfig::ListSwapMoveSelector(ListSwapMoveConfig {
                        target,
                        ..ListSwapMoveConfig::default()
                    })
                },
                slot_ids_where(list_slots, |slot| {
                    !slot.supports(ListAccessCapability::CrossPositionDistance)
                        && slot.supports(ListAccessCapability::Set)
                }),
            );
        }
        DefaultListPolicyRule::SublistChange => push_list_for_slots(
            declarations,
            DefaultLocalSearchSelectorFamily::SublistChange,
            DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
            |target| {
                MoveSelectorConfig::SublistChangeMoveSelector(SublistChangeMoveConfig {
                    target,
                    ..SublistChangeMoveConfig::default()
                })
            },
            slot_ids_with(list_slots, &[ListAccessCapability::Sublist]),
        ),
        DefaultListPolicyRule::SublistSwap => push_list_for_slots(
            declarations,
            DefaultLocalSearchSelectorFamily::SublistSwap,
            DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
            |target| {
                MoveSelectorConfig::SublistSwapMoveSelector(SublistSwapMoveConfig {
                    target,
                    ..SublistSwapMoveConfig::default()
                })
            },
            slot_ids_with(list_slots, &[ListAccessCapability::Sublist]),
        ),
        DefaultListPolicyRule::Reverse => push_list_for_slots(
            declarations,
            DefaultLocalSearchSelectorFamily::ListReverse,
            DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
            |target| {
                MoveSelectorConfig::ListReverseMoveSelector(ListReverseMoveConfig {
                    target,
                    ..ListReverseMoveConfig::default()
                })
            },
            slot_ids_with(list_slots, &[ListAccessCapability::Reverse]),
        ),
        DefaultListPolicyRule::KOpt => {
            push_list_for_slots(
                declarations,
                DefaultLocalSearchSelectorFamily::NearbyKOpt,
                DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                |target| {
                    MoveSelectorConfig::KOptMoveSelector(KOptMoveSelectorConfig {
                        max_nearby: DEFAULT_LIST_NEARBY_LIMIT,
                        target,
                        ..KOptMoveSelectorConfig::default()
                    })
                },
                slot_ids_with(
                    list_slots,
                    &[
                        ListAccessCapability::Reverse,
                        ListAccessCapability::IntraPositionDistance,
                    ],
                ),
            );
            push_list_for_slots(
                declarations,
                DefaultLocalSearchSelectorFamily::UnboundedKOpt,
                DefaultSelectorCapabilityPolicy::UnboundedKOptWithoutIntraPositionDistance,
                |target| {
                    MoveSelectorConfig::KOptMoveSelector(KOptMoveSelectorConfig {
                        target,
                        ..KOptMoveSelectorConfig::default()
                    })
                },
                slot_ids_where(list_slots, |slot| {
                    slot.supports(ListAccessCapability::Reverse)
                        && !slot.supports(ListAccessCapability::IntraPositionDistance)
                }),
            );
        }
        DefaultListPolicyRule::Ruin => {
            // One ruin per list, so grouped lists get bounded joint recreate.
            for slot in list_slots {
                let grouped = slot.supports(ListAccessCapability::ElementGroups);
                push_list(
                    declarations,
                    DefaultLocalSearchSelectorFamily::ListRuin,
                    DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
                    MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig {
                        max_member_distance: grouped.then_some(DEFAULT_GROUP_MEMBER_DISTANCE),
                        max_group_owners: grouped.then_some(DEFAULT_GROUP_OWNERS),
                        target: target_for(&slot.identity()),
                        ..ListRuinMoveSelectorConfig::default()
                    }),
                    vec![slot.identity()],
                );
            }
        }
    }
}

fn push_list(
    declarations: &mut Vec<DefaultLocalSearchSelectorDeclaration>,
    family: DefaultLocalSearchSelectorFamily,
    capability_policy: DefaultSelectorCapabilityPolicy,
    config: MoveSelectorConfig,
    slots: Vec<RuntimeScalarSlotId>,
) {
    declarations.push(DefaultLocalSearchSelectorDeclaration {
        family,
        capability_policy,
        config,
        slots,
    });
}

fn push_list_for_slots(
    declarations: &mut Vec<DefaultLocalSearchSelectorDeclaration>,
    family: DefaultLocalSearchSelectorFamily,
    capability_policy: DefaultSelectorCapabilityPolicy,
    make_config: impl Fn(VariableTargetConfig) -> MoveSelectorConfig,
    slots: impl Iterator<Item = RuntimeScalarSlotId>,
) {
    for slot in slots {
        let config = make_config(target_for(&slot));
        push_list(declarations, family, capability_policy, config, vec![slot]);
    }
}

fn slot_ids_with<'a, S, V, DM, IDM>(
    list_slots: &'a [CompiledListSlot<S, V, DM, IDM>],
    required: &'a [ListAccessCapability],
) -> impl Iterator<Item = RuntimeScalarSlotId> + 'a {
    slot_ids_where(list_slots, move |slot| {
        required.iter().all(|capability| slot.supports(*capability))
    })
}

fn slot_ids_where<'a, S, V, DM, IDM>(
    list_slots: &'a [CompiledListSlot<S, V, DM, IDM>],
    predicate: impl Fn(&CompiledListSlot<S, V, DM, IDM>) -> bool + 'a,
) -> impl Iterator<Item = RuntimeScalarSlotId> + 'a {
    list_slots
        .iter()
        .filter(move |slot| predicate(slot))
        .map(|slot| slot.identity())
}

pub(super) fn supports_precedence_moves<S, V, DM, IDM>(
    slot: &CompiledListSlot<S, V, DM, IDM>,
) -> bool {
    [
        ListAccessCapability::Precedence,
        ListAccessCapability::Set,
        ListAccessCapability::Reverse,
        ListAccessCapability::Sublist,
    ]
    .into_iter()
    .all(|capability| slot.supports(capability))
}
