//! Physical emission for canonical list-ruin coordinates.

use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;

use smallvec::SmallVec;

use crate::heuristic::r#move::list_kernel::RuinSources;
use crate::heuristic::r#move::Move;

/// Converts a selected ruin coordinate set into its concrete move carrier.
///
/// Enumeration, random draw order, and candidate ownership live in
/// [`super::RuinCursor`]; emitters may not filter or reorder coordinates.
pub(crate) trait RuinEmitter<S: PlanningSolution>: Send + Sync + Debug {
    type Move: Move<S>;

    /// Probe a single legal owner for the next handoff. The cursor chooses
    /// among owners and retains the original draw when no metric is finite.
    fn neighbor(
        &self,
        _solution: &S,
        _from: (usize, usize),
        _target: (usize, usize),
        _limit: usize,
        _work: &mut impl crate::stats::choice::Observe,
    ) -> Option<(f64, usize)> {
        None
    }

    /// Independent coordinated proposal on an omitted adaptive reconstruction turn.
    fn repartition(
        &self,
        _solution: &S,
        _routes: &[(usize, usize)],
        _seed: u64,
        _work: &mut impl crate::stats::choice::Observe,
    ) -> Option<Self::Move> {
        None
    }

    fn regional(&self, _removed: SmallVec<[(usize, usize); 8]>) -> Option<Self::Move> {
        None
    }

    fn chain(&self, _sources: SmallVec<[(usize, usize); 8]>, _widen: bool) -> Option<Self::Move> {
        None
    }

    /// Optional whole-owner draw in an adaptive default neighborhood.
    fn eliminate(&self, _entity: usize, _len: usize, _widen: bool) -> Option<Self::Move> {
        None
    }

    /// `solution` is the working solution the cursor draws from, before the
    /// ruin removes anything.
    fn emit_ruin(&self, solution: &S, entity: usize, indices: SmallVec<[usize; 8]>) -> Self::Move;
}

/// Converts ruin coordinates spanning several lists into one move carrier.
///
/// `sources` holds distinct entities in ascending order, each with ascending
/// distinct positions; the emitter takes it by ownership.
pub(crate) trait MultiRuinEmitter<S: PlanningSolution>: RuinEmitter<S> {
    fn emit_ruin_sources(
        &self,
        solution: &S,
        sources: RuinSources,
        max_count: usize,
        max_routes: usize,
        eligible: impl Fn(usize, usize) -> bool,
    ) -> Option<Self::Move>;
}
