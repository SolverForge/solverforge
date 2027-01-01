//! Group move emission over the shared runtime list emitter.

use std::fmt;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;

use crate::heuristic::r#move::list_kernel::{
    GroupChangeCoordinates, GroupRef, GroupRuinPlan, GroupSnapshot, GroupSwapCoordinates,
    RuinSources, SwapTable,
};
use crate::heuristic::selector::list_kernel::{
    GroupChangeEmitter, GroupSwapEmitter, MultiRuinEmitter, RuinEmitter,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::list_groups::{JointBounds, ListElementGroups, ListGroupPlacement};

use super::emission::RuntimeListEmitter;
use super::{RuntimeListMove, RuntimeListRecipe};

#[cfg(test)]
thread_local! {
    pub(super) static GROUP_EMISSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a, S, V, DM, IDM> GroupChangeEmitter<'a, S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_group_change(
        &self,
        coordinates: GroupChangeCoordinates<'a>,
        table: Option<&Vec<GroupSnapshot>>,
    ) -> Self::Move {
        #[cfg(test)]
        GROUP_EMISSIONS.set(GROUP_EMISSIONS.get() + 1);
        RuntimeListMove::with_group_table(
            RuntimeListRecipe::GroupChange {
                access: self.move_access(),
                coordinates,
            },
            table.map(GroupRef::Change),
        )
    }
}

impl<'a, S, V, DM, IDM> GroupSwapEmitter<'a, S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_group_swap(
        &self,
        coordinates: GroupSwapCoordinates<'a>,
        table: Option<&SwapTable>,
    ) -> Self::Move {
        #[cfg(test)]
        GROUP_EMISSIONS.set(GROUP_EMISSIONS.get() + 1);
        RuntimeListMove::with_group_table(
            RuntimeListRecipe::GroupSwap {
                access: self.move_access(),
                coordinates,
            },
            table.map(GroupRef::Swap),
        )
    }
}

/// Ruin emission for a list with element groups: every ruined element takes
/// its whole group along, and recreate places each group jointly.
pub(super) struct GroupedRuinEmitter<'a, S, V, DM, IDM> {
    inner: RuntimeListEmitter<'a, S, V, DM, IDM>,
    groups: ListElementGroups,
    placement: ListGroupPlacement,
    /// Group of the element at `[entity][position]`, `u32::MAX` if none.
    group_at: Vec<Vec<u32>>,
    bounds: JointBounds,
}

impl<'a, S, V, DM, IDM> GroupedRuinEmitter<'a, S, V, DM, IDM> {
    pub(super) fn new(
        inner: RuntimeListEmitter<'a, S, V, DM, IDM>,
        groups: ListElementGroups,
        placement: ListGroupPlacement,
        list_lens: &[usize],
        bounds: JointBounds,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<Self> {
        let mut group_at = Vec::with_capacity(list_lens.len());
        for &len in list_lens {
            if work.stopped() {
                return None;
            }
            group_at.push(vec![u32::MAX; len]);
        }
        for group in 0..groups.group_count() {
            for member in 0..groups.members(group).len() {
                if work.stopped() {
                    return None;
                }
                if let Some((entity, position)) = placement.member_position(&groups, group, member)
                {
                    group_at[entity][position] =
                        u32::try_from(group).expect("group count fits in u32");
                }
            }
        }
        Some(Self {
            inner,
            groups,
            placement,
            group_at,
            bounds,
        })
    }
}

impl<'a, S, V, DM, IDM> fmt::Debug for GroupedRuinEmitter<'a, S, V, DM, IDM> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GroupedRuinEmitter")
            .field("group_count", &self.groups.group_count())
            .field("bounds", &self.bounds)
            .finish_non_exhaustive()
    }
}

impl<'a, S, V, DM, IDM> GroupedRuinEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    /// Check each group once, at its first declared member, even if it is
    /// not the first position on the route.
    pub(super) fn can_empty(
        &self,
        entity: usize,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Result<bool, ()> {
        for (pos, &group) in self.group_at[entity].iter().enumerate() {
            if work.stopped() {
                return Err(());
            }
            if group == u32::MAX {
                continue;
            }
            let group = group as usize;
            let Some((owner, first)) = self.placement.member_position(&self.groups, group, 0)
            else {
                return Ok(false);
            };
            if owner != entity {
                return Ok(false);
            }
            if first != pos {
                continue;
            }
            for i in 1..self.groups.members(group).len() {
                if work.stopped() {
                    return Err(());
                }
                if self
                    .placement
                    .member_position(&self.groups, group, i)
                    .is_none_or(|(e, _)| e != entity)
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub(super) fn chain_unit_allowed(
        &self,
        owner: usize,
        pos: usize,
        allowed: impl Fn(usize) -> bool,
    ) -> bool {
        let group = self.group_at[owner][pos];
        if group == u32::MAX {
            return allowed(pos);
        }
        let group = group as usize;
        let len = self.groups.members(group).len();
        len <= 4
            && (0..len).all(|i| {
                self.placement
                    .member_position(&self.groups, group, i)
                    .is_some_and(|(e, p)| e == owner && allowed(p))
            })
    }

    /// One ruin unit per ungrouped position and per distinct group, in source
    /// order with positions ascending per list.
    fn group_ruin_plan(&self, sources: impl Iterator<Item = (usize, usize)>) -> GroupRuinPlan {
        let mut removed = SmallVec::new();
        let mut unit_ends = SmallVec::new();
        let mut seen: SmallVec<[u32; 8]> = SmallVec::new();
        for (entity, index) in sources {
            let group = self.group_at[entity][index];
            if group == u32::MAX {
                removed.push((entity, index));
            } else if seen.contains(&group) {
                continue;
            } else {
                seen.push(group);
                let group = group as usize;
                removed.extend((0..self.groups.members(group).len()).filter_map(|member| {
                    self.placement.member_position(&self.groups, group, member)
                }));
            }
            unit_ends.push(u16::try_from(removed.len()).expect("a ruin removes few elements"));
        }
        GroupRuinPlan {
            removed,
            unit_ends,
            regional: false,
            eliminate: false,
            widen: false,
            chain: false,
            bounds: self.bounds,
            skip_empty_destinations: self.inner.skip_empty_destinations(),
        }
    }

    fn group_ruin(&self, plan: GroupRuinPlan) -> RuntimeListMove<'a, S, V, DM, IDM> {
        self.inner.move_from_recipe(RuntimeListRecipe::GroupRuin {
            access: self.inner.move_access(),
            plan,
        })
    }
}

impl<'a, S, V, DM, IDM> RuinEmitter<S> for GroupedRuinEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn chain(&self, sources: SmallVec<[(usize, usize); 8]>, _widen: bool) -> Option<Self::Move> {
        if !sources
            .iter()
            .all(|&(owner, pos)| self.chain_unit_allowed(owner, pos, |_| true))
        {
            return None;
        }
        let mut plan = self.group_ruin_plan(sources.into_iter());
        plan.chain = true;
        Some(self.group_ruin(plan))
    }

    fn eliminate(&self, entity: usize, len: usize, widen: bool) -> Option<Self::Move> {
        let mut plan = self.group_ruin_plan((0..len).map(|p| (entity, p)));
        plan.eliminate = true;
        plan.widen = widen;
        Some(self.group_ruin(plan))
    }

    fn emit_ruin(
        &self,
        _solution: &S,
        entity: usize,
        mut indices: SmallVec<[usize; 8]>,
    ) -> Self::Move {
        indices.sort_unstable();
        self.group_ruin(self.group_ruin_plan(indices.into_iter().map(|p| (entity, p))))
    }
}

impl<'a, S, V, DM, IDM> MultiRuinEmitter<S> for GroupedRuinEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn emit_ruin_sources(
        &self,
        _solution: &S,
        mut sources: RuinSources,
        max_count: usize,
        max_routes: usize,
        eligible: impl Fn(usize, usize) -> bool,
    ) -> Option<Self::Move> {
        sources.sort_positions();
        let plan = self.group_ruin_plan(
            sources
                .iter()
                .flat_map(|(entity, indices)| indices.iter().map(move |&pos| (entity, pos))),
        );
        if plan.removed.len() > max_count {
            return None;
        }
        let mov = self.group_ruin(plan);
        if mov.owners().len() > max_routes {
            return None;
        }
        let RuntimeListRecipe::GroupRuin { plan, .. } = mov.recipe() else {
            unreachable!()
        };
        // Validate the expanded segments without reordering the recreate units.
        for &(entity, position) in &plan.removed {
            if !eligible(entity, position) {
                return None;
            }
            let first = plan
                .removed
                .iter()
                .all(|&(other, offset)| other != entity || offset >= position);
            if !first && !plan.removed.contains(&(entity, position - 1)) {
                return None;
            }
        }
        Some(mov)
    }
}
