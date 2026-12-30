//! Prepared runtime node types and construction lowering.
//!
//! The graph instantiator and staged-default executor use this one lowering:
//! both resolve list declarations to compact catalog indexes.  The live
//! executor owns source binding at the first reached construction boundary.

use std::collections::HashMap;
use std::fmt;

use solverforge_core::domain::PlanningSolution;

use crate::builder::ScalarGroupBinding;
use crate::descriptor::ResolvedVariableBinding;
use crate::phase::construction::{ScalarConstructionSchedule, ScalarOrMixedSlotOrder};

use super::super::super::defaults::DefaultRuntimeBindings;
use super::super::super::graph::{CompiledConstruction, ListConstructionKind};
use super::super::super::types::{CompiledListSlot, CompiledScalarSlot, RuntimeSlotId};
use super::RuntimeInstantiationError;
use crate::builder::context::{
    bind_runtime_list_source, RuntimeListElement, RuntimeListSourceIndex,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

/// A compact reference into one solve-owned structural list-source catalog.
///
/// `phase_index` is retained for an actionable error should this source be
/// bound for the first time at this reached phase.  The catalog entry itself
/// is immutable; its source index is cached when a reached construction node
/// validates the current assignment before deciding whether work remains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreparedListSlot {
    pub(crate) catalog_index: usize,
    pub(crate) phase_index: usize,
}

impl PreparedListSlot {
    pub(super) fn new(phase_index: usize, catalog_index: usize) -> Self {
        Self {
            catalog_index,
            phase_index,
        }
    }
}

/// Explicit construction variants after source binding.
///
/// Clarke-Wright and K-opt remain distinct variants so a caller cannot route
/// savings construction through insertion or infer post-construction K-opt
/// from an initial default-state snapshot.
#[expect(
    clippy::large_enum_variant,
    reason = "prepared construction is a value-owned per-solve graph"
)]
pub(crate) enum PreparedConstruction<S, V, DM, IDM> {
    ScalarOrMixed {
        config: solverforge_config::ConstructionHeuristicConfig,
        schedule: ScalarConstructionSchedule,
        scalar_slots: Vec<CompiledScalarSlot<S>>,
        list_slots: Vec<PreparedListSlot>,
        slot_order: Vec<ScalarOrMixedSlotOrder>,
    },
    RoundRobin {
        config: solverforge_config::ConstructionHeuristicConfig,
        slots: Vec<PreparedListSlot>,
    },
    CheapestInsertion {
        config: solverforge_config::ConstructionHeuristicConfig,
        slots: Vec<PreparedListSlot>,
    },
    RegretInsertion {
        config: solverforge_config::ConstructionHeuristicConfig,
        slots: Vec<PreparedListSlot>,
    },
    ClarkeWright {
        config: solverforge_config::ConstructionHeuristicConfig,
        slots: Vec<PreparedListSlot>,
    },
    KOpt {
        config: solverforge_config::ConstructionHeuristicConfig,
        slots: Vec<CompiledListSlot<S, V, DM, IDM>>,
    },
    GroupedScalar {
        config: solverforge_config::ConstructionHeuristicConfig,
        group_index: usize,
        group: ScalarGroupBinding<S>,
        scalar_bindings: Vec<ResolvedVariableBinding<S>>,
    },
}

/// A default-runtime declaration prepared for one solve but not yet selected.
pub(crate) struct PreparedDefaultRuntime<S, V, DM, IDM> {
    pub(crate) bindings: DefaultRuntimeBindings<S, V, DM, IDM>,
    /// Original graph position used when a staged child resolves a structural
    /// source-catalog entry.  It must not bind a source until that child is
    /// actually reached.
    pub(crate) phase_index: usize,
}

/// One prepared node in the eventual direct/retained runtime runner.
#[expect(
    clippy::large_enum_variant,
    reason = "prepared phases remain value-owned without execution-time indirection"
)]
pub(crate) enum PreparedRuntimePhase<S, V, DM, IDM, Extension> {
    Construction(PreparedConstruction<S, V, DM, IDM>),
    /// Local search borrows its frozen declaration from the owned compiled
    /// graph at lowering time; preparation retains no duplicate graph data.
    LocalSearch(PreparedLocalSearchMarker),
    Extension(Extension),
    DefaultRuntime(PreparedDefaultRuntime<S, V, DM, IDM>),
}

/// Structural marker that one compiled local-search phase instantiated without
/// copying its immutable declaration graphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreparedLocalSearchMarker;

/// One per-solve graph instantiation. It intentionally has no `PhaseSequence`:
/// the future unified runner consumes these prepared nodes directly.
pub(crate) struct PreparedRuntimeExecution<S, V, DM, IDM, Extension> {
    pub(crate) adaptive_construction: bool,
    pub(crate) phases: Vec<PreparedRuntimePhase<S, V, DM, IDM, Extension>>,
    pub(super) list_source_catalog: PreparedListSourceCatalog,
    /// Per-solve binding cache. A source is bound only once, at the first
    /// reached source-backed construction node, then survives pause and resume
    /// without repeated declaration enumeration.
    pub(super) list_source_indices: Vec<Option<RuntimeListSourceIndex<RuntimeListElement<V>>>>,
}

impl<S, V, DM, IDM, Extension> PreparedRuntimeExecution<S, V, DM, IDM, Extension>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    /// Returns the exact current work for one reached list-source boundary.
    ///
    /// First use binds the declaration and returns the binder's already
    /// validated unassigned entries. Later use refreshes only the assignment
    /// against the cached index. This method is intentionally mutable instead
    /// of using `RefCell` or a lock: the compiled runner owns the execution
    /// state for its full solve, including pause/resume.
    pub(crate) fn current_list_source_work(
        &mut self,
        slot: PreparedListSlot,
        declaration: &CompiledListSlot<S, V, DM, IDM>,
        solution: &S,
    ) -> Result<Vec<usize>, RuntimeInstantiationError> {
        let target = declaration.identity();
        if let Some(source_index) = &mut self.list_source_indices[slot.catalog_index] {
            return source_index
                .refresh(declaration, solution)
                .map_err(|error| RuntimeInstantiationError {
                    phase_index: slot.phase_index,
                    kind: super::RuntimeInstantiationErrorKind::SourceRefresh { target, error },
                });
        }
        let binding = bind_runtime_list_source(declaration, solution).map_err(|error| {
            RuntimeInstantiationError {
                phase_index: slot.phase_index,
                kind: super::RuntimeInstantiationErrorKind::SourceBinding { target, error },
            }
        })?;
        let (source_index, unassigned) = binding.into_parts();
        self.list_source_indices[slot.catalog_index] = Some(source_index);
        Ok(unassigned)
    }

    /// Forgets every bound list source so the next reached construction
    /// rebinds against a solution whose elements may have been added or
    /// removed by a problem change.
    pub(crate) fn reset_list_source_bindings(&mut self) {
        self.list_source_indices.fill_with(|| None);
    }

    pub(crate) fn current_list_unassigned_count(
        &mut self,
        phase_index: usize,
        slot: &CompiledListSlot<S, V, DM, IDM>,
        solution: &S,
    ) -> Result<usize, RuntimeInstantiationError> {
        let catalog_index = self
            .list_source_catalog
            .index_for(phase_index, slot.identity())?;
        self.current_list_source_work(
            PreparedListSlot::new(phase_index, catalog_index),
            slot,
            solution,
        )
        .map(|unassigned| unassigned.len())
    }

    /// The element count of a slot's source when a construction already
    /// bound it; `None` while unbound.
    pub(crate) fn bound_list_source_len(
        &self,
        phase_index: usize,
        slot: &CompiledListSlot<S, V, DM, IDM>,
    ) -> Result<Option<usize>, RuntimeInstantiationError> {
        let catalog_index = self
            .list_source_catalog
            .index_for(phase_index, slot.identity())?;
        Ok(self.list_source_indices[catalog_index]
            .as_ref()
            .map(|source_index| source_index.source_count()))
    }

    /// Lends unassigned payloads to a single construction kernel.
    pub(crate) fn bound_list_source_mut(
        &mut self,
        slot: PreparedListSlot,
    ) -> &mut RuntimeListSourceIndex<RuntimeListElement<V>> {
        self.list_source_indices[slot.catalog_index]
            .as_mut()
            .expect("a reached prepared list source must be bound before execution")
    }

    /// Split the cache in catalog order. The executor maps declaration order
    /// to the resulting compact indices independently of this borrow order.
    pub(crate) fn mixed_list_sources<'a>(
        &'a mut self,
        declarations: &'a [CompiledListSlot<S, V, DM, IDM>],
        mut active: Vec<(usize, PreparedListSlot, Vec<usize>)>,
        compact: &mut [Option<usize>],
    ) -> Vec<crate::phase::construction::FrozenRuntimeListConstructionSlot<'a, S, V, DM, IDM>> {
        active.sort_unstable_by_key(|(_, slot, _)| slot.catalog_index);
        let mut tail = self.list_source_indices.as_mut_slice();
        let mut base = 0;
        let mut slots = Vec::with_capacity(active.len());
        for (old_index, slot, unassigned) in active {
            let index = slot.catalog_index;
            let (source, rest) = tail[index - base..]
                .split_first_mut()
                .expect("registered list slot");
            base = index + 1;
            tail = rest;
            compact[old_index] = Some(slots.len());
            slots.push(
                crate::phase::construction::FrozenRuntimeListConstructionSlot {
                    slot: &declarations[index],
                    source_index: source.as_mut().expect("bound mixed construction source"),
                    unassigned,
                },
            );
        }
        slots
    }

    #[cfg(test)]
    pub(crate) fn bound_list_source_count(&self) -> usize {
        self.list_source_indices
            .iter()
            .filter(|source| source.is_some())
            .count()
    }

    /// Prepares a construction child resolved by a staged default runtime.
    ///
    /// The default graph can select a child only after earlier construction
    /// has changed the working solution. This conversion resolves its frozen
    /// structural catalog entries only; the reached child binds and validates
    /// a source later, before deciding whether current work remains.
    pub(crate) fn prepare_resolved_construction(
        &self,
        phase_index: usize,
        construction: &CompiledConstruction<S, V, DM, IDM>,
    ) -> Result<PreparedConstruction<S, V, DM, IDM>, RuntimeInstantiationError> {
        prepare_construction(phase_index, construction, &self.list_source_catalog)
    }
}

/// Indexes the complete default binding slice, not the subset selected by a phase.
pub(super) struct PreparedListSourceCatalog {
    by_identity: HashMap<RuntimeSlotId, usize>,
}

impl PreparedListSourceCatalog {
    pub(super) fn new(identities: impl Iterator<Item = RuntimeSlotId>) -> Self {
        Self {
            by_identity: identities
                .enumerate()
                .map(|(index, id)| (id, index))
                .collect(),
        }
    }

    fn index_for(
        &self,
        phase_index: usize,
        target: RuntimeSlotId,
    ) -> Result<usize, RuntimeInstantiationError> {
        self.by_identity
            .get(&target)
            .copied()
            .ok_or(RuntimeInstantiationError {
                phase_index,
                kind: super::RuntimeInstantiationErrorKind::MissingRegisteredSource { target },
            })
    }
}

/// Resolve configured and staged construction against the same source indexes.
pub(super) fn prepare_construction<S, V, DM, IDM>(
    phase_index: usize,
    construction: &CompiledConstruction<S, V, DM, IDM>,
    sources: &PreparedListSourceCatalog,
) -> Result<PreparedConstruction<S, V, DM, IDM>, RuntimeInstantiationError>
where
    S: Clone,
    V: Clone,
    DM: Clone,
    IDM: Clone,
{
    let resolve_slots = |slots: &[CompiledListSlot<S, V, DM, IDM>]| {
        slots
            .iter()
            .map(|slot| {
                sources
                    .index_for(phase_index, slot.identity())
                    .map(|index| PreparedListSlot::new(phase_index, index))
            })
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(match construction {
        CompiledConstruction::ScalarOrMixed {
            config,
            schedule,
            scalar_slots,
            list_slots,
            slot_order,
        } => PreparedConstruction::ScalarOrMixed {
            config: config.clone(),
            schedule: *schedule,
            scalar_slots: scalar_slots.clone(),
            list_slots: resolve_slots(list_slots)?,
            slot_order: slot_order.clone(),
        },
        CompiledConstruction::List {
            kind,
            config,
            slots,
        } => match kind {
            ListConstructionKind::RoundRobin => PreparedConstruction::RoundRobin {
                config: config.clone(),
                slots: resolve_slots(slots)?,
            },
            ListConstructionKind::CheapestInsertion => PreparedConstruction::CheapestInsertion {
                config: config.clone(),
                slots: resolve_slots(slots)?,
            },
            ListConstructionKind::RegretInsertion => PreparedConstruction::RegretInsertion {
                config: config.clone(),
                slots: resolve_slots(slots)?,
            },
            ListConstructionKind::ClarkeWright => PreparedConstruction::ClarkeWright {
                config: config.clone(),
                slots: resolve_slots(slots)?,
            },
            ListConstructionKind::KOpt => PreparedConstruction::KOpt {
                config: config.clone(),
                slots: slots.clone(),
            },
        },
        CompiledConstruction::GroupedScalar {
            config,
            group_index,
            group,
            scalar_bindings,
        } => PreparedConstruction::GroupedScalar {
            config: config.clone(),
            group_index: *group_index,
            group: group.clone(),
            scalar_bindings: scalar_bindings.clone(),
        },
    })
}
