use super::*;
use crate::stream::{collector::Accumulator, relational::operator::GroupNode};

/// Builder holding a terminal's impact and weight until it is named.
///
/// `Scorers` is `()` for the first terminal; [`first_named`](Self::first_named)
/// finalizes it, [`named`](Self::named) appends to an existing chain.
pub struct SharedOperatorBuilder<S, O, A, Scorers, W, Sc> {
    pub(super) terminal: SharedOperatorTerminal<S, O, A, Scorers, Sc>,
    pub(super) impact: ImpactType,
    pub(super) weight: W,
    pub(super) hard: Option<bool>,
}

impl<S, O, A, W, Sc> SharedOperatorBuilder<S, O, A, (), W, Sc> {
    /// Starts the first terminal over `operator`. Hardness comes from
    /// `adapter.is_hard(&weight)`.
    pub fn first(operator: O, adapter: A, impact: ImpactType, weight: W) -> Self {
        Self {
            terminal: SharedOperatorTerminal {
                operator,
                adapter,
                scorers: (),
                sequences: None,
                removed: Vec::new(),
                inserted: Vec::new(),
                update_count: 0,
                changed_key_count: 0,
                marker: PhantomData,
            },
            impact,
            weight,
            hard: None,
        }
    }

    /// Like [`first`](Self::first), with explicit hardness.
    pub fn first_with_hard(
        operator: O,
        adapter: A,
        impact: ImpactType,
        weight: W,
        hard: bool,
    ) -> Self {
        let mut builder = Self::first(operator, adapter, impact, weight);
        builder.hard = Some(hard);
        builder
    }
}

impl<S, O, F, C, K, Acc: Accumulator<V, R>, V, R, A, W, Sc>
    SharedOperatorBuilder<S, GroupNode<O, F, C, K, Acc, V, R>, A, (), W, Sc>
{
    pub(crate) fn with_sequence_groups(
        mut self,
        enabled: bool,
        append: sequences::Append<GroupNode<O, F, C, K, Acc, V, R>>,
    ) -> Self {
        if enabled {
            self.terminal.sequences = Some(Box::new(sequences::ActiveGroups::new(
                append,
                GroupNode::sequence_removals,
            )));
        }
        self
    }
}

impl<S, O, A, W, Sc> SharedOperatorBuilder<S, O, A, (), W, Sc>
where
    S: Send + Sync + 'static,
    O: GroupedOperator<S> + Send + Sync,
    A: AdaptWeight<S, O, W, Sc>,
    Sc: Score,
{
    /// Names the first terminal, producing a one-scorer terminal.
    pub fn first_named(
        self,
        name: &str,
    ) -> SharedOperatorTerminal<S, O, A, OperatorScorer<A::RowWeight, Sc>, Sc> {
        let hard = self
            .hard
            .unwrap_or_else(|| self.terminal.adapter.is_hard(&self.weight));
        let row_weight = self.terminal.adapter.adapt(self.weight);
        SharedOperatorTerminal {
            operator: self.terminal.operator,
            sequences: self.terminal.sequences,
            adapter: self.terminal.adapter,
            scorers: OperatorScorer::new(
                ConstraintRef::new("", name),
                self.impact,
                row_weight,
                hard,
            ),
            removed: self.terminal.removed,
            inserted: self.terminal.inserted,
            update_count: self.terminal.update_count,
            changed_key_count: self.terminal.changed_key_count,
            marker: PhantomData,
        }
    }
}

impl<S, O, A, Scorers, W, Sc> SharedOperatorBuilder<S, O, A, Scorers, W, Sc>
where
    S: Send + Sync + 'static,
    O: GroupedOperator<S> + Send + Sync,
    A: AdaptWeight<S, O, W, Sc>,
    Scorers: OperatorScorerSet<S, O, Sc>,
    Sc: Score,
{
    /// Names this terminal and appends it to the scorer chain.
    pub fn named(
        self,
        name: &str,
    ) -> SharedOperatorTerminal<S, O, A, ScorerChain<(Scorers, OperatorScorer<A::RowWeight, Sc>)>, Sc>
    {
        let hard = self
            .hard
            .unwrap_or_else(|| self.terminal.adapter.is_hard(&self.weight));
        let scorer = OperatorScorer::new(
            ConstraintRef::new("", name),
            self.impact,
            self.terminal.adapter.adapt(self.weight),
            hard,
        );
        SharedOperatorTerminal {
            operator: self.terminal.operator,
            sequences: self.terminal.sequences,
            adapter: self.terminal.adapter,
            scorers: ScorerChain((self.terminal.scorers, scorer)),
            removed: self.terminal.removed,
            inserted: self.terminal.inserted,
            update_count: self.terminal.update_count,
            changed_key_count: self.terminal.changed_key_count,
            marker: PhantomData,
        }
    }
}
