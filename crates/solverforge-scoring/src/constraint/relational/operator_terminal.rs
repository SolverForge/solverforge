use crate::api::{
    analysis::{ConstraintJustification, DetailedConstraintMatch},
    constraint_set::{EditCoupling, IncrementalConstraint, ListField},
};
use crate::constraint::score_sum::{checked, ScoreSum};
use crate::stream::relational::{
    operator::{ExplainOperator, Operator, RowOrigin},
    HandleMap, RowHandle,
};
use solverforge_core::{score::Score, ConstraintRef, ImpactType};
use std::marker::PhantomData;

/// Scoring terminal over a concrete operator tree, independent of row arity.
/// Weight closures borrow the complete row; retention stores unsigned row
/// weights (the impact is applied when they are summed),
/// never entities or solution references.
pub struct OperatorTerminal<S, O, W, Sc> {
    constraint_ref: ConstraintRef,
    impact: ImpactType,
    operator: O,
    weight: W,
    hard: bool,
    scores: HandleMap<Sc>,
    /// Reused notification buffers for the incremental contract.
    removed: Vec<RowHandle>,
    inserted: Vec<RowHandle>,
    initialized: bool,
    marker: PhantomData<fn() -> S>,
}

impl<S, O, W, Sc> OperatorTerminal<S, O, W, Sc> {
    /// Creates the terminal. `impact` signs every retained row weight; `hard` is
    /// the reported hardness.
    pub fn new(
        constraint_ref: ConstraintRef,
        impact: ImpactType,
        operator: O,
        weight: W,
        hard: bool,
    ) -> Self {
        Self {
            constraint_ref,
            impact,
            operator,
            weight,
            hard,
            scores: HandleMap::new(),
            removed: Vec::new(),
            inserted: Vec::new(),
            initialized: false,
            marker: PhantomData,
        }
    }
}
impl<S, O, W, Sc: Score> OperatorTerminal<S, O, W, Sc> {
    fn signed_checked(&self, score: Sc) -> Sc {
        match self.impact {
            ImpactType::Penalty => -score,
            ImpactType::Reward => score,
        }
    }
}
impl<S, O, W, Sc> OperatorTerminal<S, O, W, Sc>
where
    S: 'static,
    O: Operator<S>,
    W: for<'a> Fn(&S, &O::View<'a>) -> Sc,
    Sc: Score,
{
    #[inline(always)]
    fn apply_changes(
        &mut self,
        solution: &S,
        removed: &[RowHandle],
        inserted: &[RowHandle],
    ) -> (Sc, bool) {
        let mut total = ScoreSum::new();
        for h in removed.iter().copied() {
            if let Some(weight) = self.scores.remove(h) {
                total.sub(weight);
            }
        }
        for h in inserted.iter().copied() {
            let row = self
                .operator
                .resolve(solution, h)
                .expect("inserted terminal row");
            let weight = (self.weight)(solution, &row);
            assert!(
                self.scores.insert(h, weight).is_none(),
                "duplicate terminal delta"
            );
            total.add(weight);
        }
        total.into_parts_with(self.impact)
    }
}
impl<S, O, W, Sc> IncrementalConstraint<S, Sc> for OperatorTerminal<S, O, W, Sc>
where
    S: Send + Sync + 'static,
    O: Operator<S> + Send + Sync,
    W: for<'a> Fn(&S, &O::View<'a>) -> Sc + Send + Sync,
    Sc: Score,
    O: ExplainOperator<S>,
{
    fn evaluate(&self, solution: &S) -> Sc {
        let mut score = ScoreSum::new();
        self.operator.visit_all(solution, &mut |row| {
            score.add((self.weight)(solution, &row));
        });
        score.finish_with(self.impact)
    }
    fn match_count(&self, solution: &S) -> usize {
        let mut count = 0;
        self.operator.visit_all(solution, &mut |_| {
            count += 1;
        });
        count
    }
    fn edit_coupling(&self, solution: &S, descriptor: usize, list: ListField<S>) -> EditCoupling {
        self.operator.edit_coupling(solution, descriptor, list)
    }
    #[inline(always)]
    fn initialize(&mut self, solution: &S) -> Sc {
        self.scores.clear();
        self.operator.initialize(solution);
        self.initialized = true;
        let mut total = ScoreSum::new();
        for handle in self.operator.handles() {
            let row = self
                .operator
                .resolve(solution, handle)
                .expect("live terminal row");
            let weight = (self.weight)(solution, &row);
            self.scores.insert(handle, weight);
            total.add(weight);
        }
        total.finish_with(self.impact)
    }
    #[inline(always)]
    fn on_retract(&mut self, solution: &S, index: usize, descriptor: usize) -> Sc {
        checked(self.on_retract_overflowing(solution, index, descriptor))
    }
    #[inline(always)]
    fn on_retract_overflowing(
        &mut self,
        solution: &S,
        index: usize,
        descriptor: usize,
    ) -> (Sc, bool) {
        let mut removed = std::mem::take(&mut self.removed);
        let mut inserted = std::mem::take(&mut self.inserted);
        removed.clear();
        inserted.clear();
        self.operator
            .retract(solution, descriptor, index, &mut removed, &mut inserted);
        let score = self.apply_changes(solution, &removed, &inserted);
        self.removed = removed;
        self.inserted = inserted;
        score
    }
    #[inline(always)]
    fn on_insert(&mut self, solution: &S, index: usize, descriptor: usize) -> Sc {
        checked(self.on_insert_overflowing(solution, index, descriptor))
    }
    #[inline(always)]
    fn on_insert_overflowing(
        &mut self,
        solution: &S,
        index: usize,
        descriptor: usize,
    ) -> (Sc, bool) {
        let mut removed = std::mem::take(&mut self.removed);
        let mut inserted = std::mem::take(&mut self.inserted);
        removed.clear();
        inserted.clear();
        self.operator
            .insert(solution, descriptor, index, &mut removed, &mut inserted);
        let score = self.apply_changes(solution, &removed, &inserted);
        self.removed = removed;
        self.inserted = inserted;
        score
    }
    fn reset(&mut self) {
        self.scores.clear();
        self.removed.clear();
        self.inserted.clear();
        self.operator.clear();
        self.initialized = false;
    }
    fn name(&self) -> &str {
        &self.constraint_ref.name
    }
    fn constraint_ref(&self) -> &ConstraintRef {
        &self.constraint_ref
    }
    fn is_hard(&self) -> bool {
        self.hard
    }
    fn get_matches<'a>(&'a self, solution: &S) -> Vec<DetailedConstraintMatch<'a, Sc>> {
        let mut matches = Vec::new();
        let mut record = |row: O::View<'_>, origin: RowOrigin<'_, O::Evaluation>, score| {
            let mut entities = Vec::new();
            self.operator.explain(solution, &row, origin, &mut entities);
            matches.push(DetailedConstraintMatch::new(
                &self.constraint_ref,
                score,
                ConstraintJustification::new(entities),
            ));
        };
        if self.initialized {
            for handle in self.operator.handles() {
                let row = self
                    .operator
                    .resolve(solution, handle)
                    .expect("live explanation row");
                record(
                    row,
                    RowOrigin::Retained(handle),
                    self.signed_checked(*self.scores.get(handle).expect("live terminal score")),
                );
            }
        } else {
            let evaluation = self.operator.prepare_evaluation(solution);
            self.operator
                .visit_evaluation(solution, &evaluation, &mut |row| {
                    let score = self.signed_checked((self.weight)(solution, &row));
                    record(row, RowOrigin::Evaluation(&evaluation), score);
                });
        }
        matches
    }
}
