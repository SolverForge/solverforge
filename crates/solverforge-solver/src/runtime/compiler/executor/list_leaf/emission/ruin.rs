//! Adaptive and ordinary list ruin recipes.

use super::*;

mod repartition;

impl<'a, S, V, DM, IDM> RuinEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn repartition(
        &self,
        solution: &S,
        routes: &[(usize, usize)],
        seed: u64,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<Self::Move> {
        let slot = self.recreate_scope()?;
        let plan =
            repartition::discover(slot, solution, routes, seed, false, work).or_else(|| {
                if !work.ledger().is_some_and(|ledger| ledger.extended_escape)
                    || !slot.supports_repartition()
                {
                    return None;
                }
                // Preserve the first proposal. Only sustained dry windows justify
                // extra independent regions; never consume the ordinary draw stream.
                for i in 1..=4u64 {
                    if work.stopped() {
                        return None;
                    }
                    let next = seed.wrapping_add(i.wrapping_mul(0x9e37_79b9_7f4a_7c15));
                    if let Some(plan) =
                        repartition::discover(slot, solution, routes, next, true, work)
                    {
                        return Some(plan);
                    }
                }
                None
            })?;
        Some(self.move_from_recipe(RuntimeListRecipe::Repartition {
            access: self.move_access(),
            plan: Box::new(plan),
        }))
    }

    fn regional(&self, removed: SmallVec<[(usize, usize); 8]>) -> Option<Self::Move> {
        let plan = crate::heuristic::r#move::list_kernel::GroupRuinPlan {
            unit_ends: (1..=removed.len() as u16).collect(),
            removed,
            bounds: Default::default(),
            regional: true,
            eliminate: false,
            widen: true,
            chain: false,
            skip_empty_destinations: false,
        };
        Some(self.move_from_recipe(RuntimeListRecipe::GroupRuin {
            access: self.move_access(),
            plan,
        }))
    }

    fn neighbor(
        &self,
        solution: &S,
        from: (usize, usize),
        target: (usize, usize),
        limit: usize,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<(f64, usize)> {
        super::super::recreate_scope::neighbor(
            self.recreate_scope()?,
            solution,
            from,
            target,
            limit,
            work,
        )
    }

    fn chain(&self, sources: SmallVec<[(usize, usize); 8]>, widen: bool) -> Option<Self::Move> {
        let plan = crate::heuristic::r#move::list_kernel::GroupRuinPlan {
            unit_ends: (1..=sources.len() as u16).collect(),
            removed: sources,
            bounds: Default::default(),
            regional: false,
            eliminate: false,
            widen,
            chain: true,
            skip_empty_destinations: false,
        };
        Some(self.move_from_recipe(RuntimeListRecipe::GroupRuin {
            access: self.move_access(),
            plan,
        }))
    }

    fn eliminate(&self, entity: usize, len: usize, widen: bool) -> Option<Self::Move> {
        let plan = crate::heuristic::r#move::list_kernel::GroupRuinPlan {
            removed: (0..len).map(|pos| (entity, pos)).collect(),
            unit_ends: (1..=u16::try_from(len).ok()?).collect(),
            bounds: Default::default(),
            regional: false,
            eliminate: true,
            widen,
            chain: false,
            skip_empty_destinations: false,
        };
        Some(self.move_from_recipe(RuntimeListRecipe::GroupRuin {
            access: self.move_access(),
            plan,
        }))
    }

    fn emit_ruin(&self, solution: &S, entity: usize, indices: SmallVec<[usize; 8]>) -> Self::Move {
        let sources = single_ruin_source(entity, indices);
        let destinations = self.recreate_destinations(solution, &sources);
        self.move_from_recipe(RuntimeListRecipe::Ruin {
            access: self.move_access(),
            sources,
            skip_empty_destinations: self.skip_empty_destinations,
            destinations,
        })
    }
}

impl<'a, S, V, DM, IDM> MultiRuinEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn emit_ruin_sources(
        &self,
        solution: &S,
        sources: RuinSources,
        _max_count: usize,
        _max_routes: usize,
        _eligible: impl Fn(usize, usize) -> bool,
    ) -> Option<Self::Move> {
        let destinations = self.recreate_destinations(solution, &sources);
        Some(self.move_from_recipe(RuntimeListRecipe::Ruin {
            access: self.move_access(),
            sources,
            skip_empty_destinations: self.skip_empty_destinations,
            destinations,
        }))
    }
}
