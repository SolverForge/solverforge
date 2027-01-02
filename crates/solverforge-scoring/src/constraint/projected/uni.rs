use std::marker::PhantomData;

use solverforge_core::score::Score;
use solverforge_core::{ConstraintRef, ImpactType};

use crate::api::constraint_set::IncrementalConstraint;
use crate::stream::filter::UniFilter;
use crate::stream::projected::{RowCoordinate, RowOwner, Source};
use crate::stream::relational::hash::FastMap;

/// Constraint scoring each retained projected row on its own.
///
/// Every row from `Src` that passes `F` contributes `W(row)`, signed by the
/// impact. Retained contributions are keyed by `RowCoordinate`, so an owner
/// change re-scores only that owner's rows.
pub struct Uni<S, Out, Src, F, W, Sc>
where
    Src: Source<S, Out>,
    Sc: Score,
{
    constraint_ref: ConstraintRef,
    source: Src,
    retained: Contributions<S, Out, F, W, Sc>,
    is_hard: bool,
    source_state: Option<Src::State>,
}

struct Contributions<S, Out, F, W, Sc> {
    impact_type: ImpactType,
    filter: F,
    weight: W,
    row_contributions: FastMap<RowCoordinate, Sc>,
    rows_by_owner: FastMap<RowOwner, Vec<RowCoordinate>>,
    _phantom: PhantomData<(fn() -> S, fn() -> Out)>,
}

impl<S, Out, Src, F, W, Sc> Uni<S, Out, Src, F, W, Sc>
where
    S: Send + Sync + 'static,
    Out: Send + Sync + 'static,
    Src: Source<S, Out>,
    F: UniFilter<S, Out>,
    W: Fn(&Out) -> Sc + Send + Sync,
    Sc: Score + 'static,
{
    /// Creates the constraint. `is_hard` is the reported hardness; `impact_type`
    /// signs every row weight.
    pub fn new(
        constraint_ref: ConstraintRef,
        impact_type: ImpactType,
        source: Src,
        filter: F,
        weight: W,
        is_hard: bool,
    ) -> Self {
        Self {
            constraint_ref,
            source,
            is_hard,
            source_state: None,
            retained: Contributions {
                impact_type,
                filter,
                weight,
                row_contributions: FastMap::default(),
                rows_by_owner: FastMap::default(),
                _phantom: PhantomData,
            },
        }
    }

    fn ensure_source_state(&mut self, solution: &S) {
        if self.source_state.is_none() {
            self.source_state = Some(self.source.build_state(solution));
        }
    }
}

impl<S, Out, F, W, Sc> Contributions<S, Out, F, W, Sc>
where
    F: UniFilter<S, Out>,
    W: Fn(&Out) -> Sc,
    Sc: Score,
{
    fn compute_score(&self, output: &Out) -> Sc {
        let base = (self.weight)(output);
        match self.impact_type {
            ImpactType::Penalty => -base,
            ImpactType::Reward => base,
        }
    }

    fn index_coordinate(&mut self, coordinate: RowCoordinate) {
        coordinate.for_each_owner(|owner| {
            self.rows_by_owner
                .entry(owner)
                .or_default()
                .push(coordinate);
        });
    }

    fn unindex_coordinate(&mut self, coordinate: RowCoordinate) {
        coordinate.for_each_owner(|owner| {
            let mut remove_bucket = false;
            if let Some(rows) = self.rows_by_owner.get_mut(&owner) {
                rows.retain(|candidate| *candidate != coordinate);
                remove_bucket = rows.is_empty();
            }
            if remove_bucket {
                self.rows_by_owner.remove(&owner);
            }
        });
    }

    fn insert_row(&mut self, solution: &S, coordinate: RowCoordinate, output: Out) -> Sc {
        if self.row_contributions.contains_key(&coordinate) || !self.filter.test(solution, &output)
        {
            return Sc::zero();
        }
        let contribution = self.compute_score(&output);
        self.row_contributions.insert(coordinate, contribution);
        self.index_coordinate(coordinate);
        contribution
    }

    fn retract_row(&mut self, coordinate: RowCoordinate) -> Sc {
        let Some(contribution) = self.row_contributions.remove(&coordinate) else {
            return Sc::zero();
        };
        self.unindex_coordinate(coordinate);
        -contribution
    }
}

impl<S, Out, Src, F, W, Sc> IncrementalConstraint<S, Sc> for Uni<S, Out, Src, F, W, Sc>
where
    S: Send + Sync + 'static,
    Out: Send + Sync + 'static,
    Src: Source<S, Out>,
    F: UniFilter<S, Out>,
    W: Fn(&Out) -> Sc + Send + Sync,
    Sc: Score + 'static,
{
    fn evaluate(&self, solution: &S) -> Sc {
        let state = self.source.build_state(solution);
        let mut total = Sc::zero();
        self.source.collect_all(solution, &state, |_, output| {
            if self.retained.filter.test(solution, &output) {
                total = total + self.retained.compute_score(&output);
            }
        });
        total
    }

    fn match_count(&self, solution: &S) -> usize {
        let state = self.source.build_state(solution);
        let mut count = 0;
        self.source.collect_all(solution, &state, |_, output| {
            if self.retained.filter.test(solution, &output) {
                count += 1;
            }
        });
        count
    }

    fn initialize(&mut self, solution: &S) -> Sc {
        self.reset();
        let state = self.source.build_state(solution);
        let mut total = Sc::zero();
        self.source
            .collect_all(solution, &state, |coordinate, output| {
                total = total + self.retained.insert_row(solution, coordinate, output);
            });
        self.source_state = Some(state);
        total
    }

    fn on_insert(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc {
        let owners = RowOwner::localized(&self.source, descriptor_index, entity_index);
        self.ensure_source_state(solution);
        {
            let state = self.source_state.as_mut().expect("projected source state");
            for owner in &owners {
                self.source.insert_entity_state(
                    solution,
                    state,
                    owner.source_slot,
                    owner.entity_index,
                );
            }
        }
        let mut total = Sc::zero();
        let state = self.source_state.as_ref().expect("projected source state");
        for owner in &owners {
            self.source.collect_entity(
                solution,
                state,
                owner.source_slot,
                owner.entity_index,
                |coordinate, output| {
                    total = total + self.retained.insert_row(solution, coordinate, output);
                },
            );
        }
        total
    }

    fn on_retract(&mut self, solution: &S, entity_index: usize, descriptor_index: usize) -> Sc {
        let owners = RowOwner::localized(&self.source, descriptor_index, entity_index);
        let mut total = Sc::zero();
        // Detach in source order. Retiring a shared row unlinks it from
        // later owners, so it contributes exactly once without a seen set.
        for owner in &owners {
            if let Some(rows) = self.retained.rows_by_owner.remove(owner) {
                for coordinate in rows {
                    total = total + self.retained.retract_row(coordinate);
                }
            }
        }
        if let Some(state) = self.source_state.as_mut() {
            for owner in &owners {
                self.source.retract_entity_state(
                    solution,
                    state,
                    owner.source_slot,
                    owner.entity_index,
                );
            }
        }
        total
    }

    fn reset(&mut self) {
        self.source_state = None;
        self.retained.row_contributions.clear();
        self.retained.rows_by_owner.clear();
    }

    fn name(&self) -> &str {
        &self.constraint_ref.name
    }

    fn constraint_ref(&self) -> &ConstraintRef {
        &self.constraint_ref
    }

    fn is_hard(&self) -> bool {
        self.is_hard
    }
}
