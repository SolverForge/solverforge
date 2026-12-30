use std::fmt::Debug;

use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::{ParseableScore, Score};

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::heuristic::MoveSelector;
use crate::phase::localsearch::SelectorCursorSource;
use crate::phase::localsearch::{Acceptor, LocalSearchForager, LocalSearchPhase};
use crate::RuntimeBuildResult;

use super::RuntimeModel;

pub(crate) mod custom;
pub(crate) mod partitioner;

pub(crate) use custom::{
    CustomPhaseNode, CustomSearchPhase, NoTypedExtensions, RuntimeExtensionPolicy,
    RuntimeExtensionRegistry,
};
pub(crate) use partitioner::PartitionerNode;

/// A model bound to its solution descriptor plus the solve's random seed:
/// the input custom phases and the configured runtime build from.
pub struct SearchContext<
    S,
    V = usize,
    DM = crate::heuristic::selector::DefaultCrossEntityDistanceMeter,
    IDM = crate::heuristic::selector::DefaultCrossEntityDistanceMeter,
> where
    S: PlanningSolution,
{
    descriptor: SolutionDescriptor,
    model: RuntimeModel<S, V, DM, IDM>,
    random_seed: Option<u64>,
}

impl<S, V, DM, IDM> SearchContext<S, V, DM, IDM>
where
    S: PlanningSolution,
{
    /// Binds `model` to `descriptor`.
    ///
    /// Fails with [`crate::RuntimeBuildError::Declaration`] when a dynamic
    /// model slot does not resolve against the descriptor.
    pub fn new(
        descriptor: SolutionDescriptor,
        model: RuntimeModel<S, V, DM, IDM>,
        random_seed: Option<u64>,
    ) -> RuntimeBuildResult<Self> {
        let model = model
            .resolve_dynamic_descriptor_indexes(&descriptor)
            .map_err(crate::RuntimeBuildError::declaration)?;
        Ok(Self {
            descriptor,
            model,
            random_seed,
        })
    }

    /// The solution descriptor.
    pub fn descriptor(&self) -> &SolutionDescriptor {
        &self.descriptor
    }

    /// The resolved runtime model.
    pub fn model(&self) -> &RuntimeModel<S, V, DM, IDM> {
        &self.model
    }

    pub(crate) fn into_providers(self) -> super::context::ProviderStorage<S, V, DM, IDM> {
        let mut providers = self.model.into_providers();
        // Static bindings are known only after descriptor resolution.
        if providers.registry.is_empty() && providers.lists.is_empty() {
            providers.variables = Vec::new();
        }
        providers
    }

    /// Random seed for the solve; `None` seeds from entropy.
    pub fn seed(&self) -> Option<u64> {
        self.random_seed
    }

    /// Starts a search declaration with no custom or partitioned phases.
    pub fn defaults(self) -> SearchBuilder<S, V, DM, IDM, NoTypedExtensions> {
        SearchBuilder {
            context: self,
            extensions: NoTypedExtensions,
        }
    }
}

/// Typed search authoring declaration consumed by the configured runtime.
///
/// Implementations declare one descriptor-resolved runtime model and one
/// concrete typed-extension registry. The configured runner is the sole owner
/// of graph compilation and per-solve phase preparation.
pub trait Search<
    S,
    V = usize,
    DM = crate::heuristic::selector::DefaultCrossEntityDistanceMeter,
    IDM = crate::heuristic::selector::DefaultCrossEntityDistanceMeter,
> where
    S: PlanningSolution + 'static,
    S::Score: Score + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: CrossEntityDistanceMeter<S> + Clone + Debug + Send + 'static,
    IDM: CrossEntityDistanceMeter<S> + Clone + Debug + Send + 'static,
{
    /// Concrete typed extension registry transferred with this declaration.
    type Extensions: RuntimeExtensionRegistry<S, V, DM, IDM>;

    /// Transfers descriptor-resolved authoring to the configured runtime.
    ///
    /// This intentionally exposes declaration parts rather than the private
    /// compiled graph. Bindings cannot construct, inspect, cache, or replace
    /// runtime compiler input or prepared phases.
    #[doc(hidden)]
    fn into_runtime_parts(self) -> (SearchContext<S, V, DM, IDM>, Self::Extensions);
}

pub struct SearchBuilder<S, V, DM, IDM, Extensions>
where
    S: PlanningSolution,
{
    context: SearchContext<S, V, DM, IDM>,
    extensions: Extensions,
}

impl<S, V, DM, IDM, Extensions> SearchBuilder<S, V, DM, IDM, Extensions>
where
    S: PlanningSolution,
{
    /// Transfers this typed authoring declaration without building phases.
    pub fn into_runtime_parts(self) -> (SearchContext<S, V, DM, IDM>, Extensions) {
        (self.context, self.extensions)
    }
}

impl<S, V, DM, IDM, Extensions> SearchBuilder<S, V, DM, IDM, Extensions>
where
    S: PlanningSolution + 'static,
    S::Score: Score + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: CrossEntityDistanceMeter<S> + Clone + Debug + Send + 'static,
    IDM: CrossEntityDistanceMeter<S> + Clone + Debug + Send + 'static,
    Extensions: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    pub fn phase<P, F>(
        self,
        name: &'static str,
        builder: F,
    ) -> SearchBuilder<S, V, DM, IDM, CustomPhaseNode<Extensions, F, P>>
    where
        F: Fn(&SearchContext<S, V, DM, IDM>) -> P + Send + Sync + 'static,
        P: CustomSearchPhase<S> + 'static,
    {
        assert!(
            !self.extensions.contains_custom(name),
            "custom phase `{name}` was registered more than once",
        );
        SearchBuilder {
            context: self.context,
            extensions: CustomPhaseNode::new(self.extensions, name, builder),
        }
    }

    /// Registers the partitioner a `partitioned_search` phase selects with
    /// `partitioner = "name"`. The framework runs the phase: it splits the
    /// working solution with the partitioner, solves each partition with the
    /// phase's `child_phases` on `thread_count` threads, and merges the
    /// solved partitions back.
    pub fn partitioner<P, F>(
        self,
        name: &'static str,
        builder: F,
    ) -> SearchBuilder<S, V, DM, IDM, PartitionerNode<Extensions, F, P>>
    where
        F: Fn(&SearchContext<S, V, DM, IDM>) -> P + Send + Sync + 'static,
        P: crate::phase::partitioned::SolutionPartitioner<S> + 'static,
    {
        assert!(
            !self.extensions.contains_partitioner(name),
            "partitioner `{name}` was registered more than once",
        );
        SearchBuilder {
            context: self.context,
            extensions: PartitionerNode::new(self.extensions, name, builder),
        }
    }
}

impl<S, V, DM, IDM, Extensions> Search<S, V, DM, IDM> for SearchBuilder<S, V, DM, IDM, Extensions>
where
    S: PlanningSolution + 'static,
    S::Score: Score + ParseableScore,
    V: Clone + PartialEq + Send + Sync + Debug + 'static,
    DM: CrossEntityDistanceMeter<S> + Clone + Debug + Send + 'static,
    IDM: CrossEntityDistanceMeter<S> + Clone + Debug + Send + 'static,
    Extensions: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    type Extensions = Extensions;

    fn into_runtime_parts(self) -> (SearchContext<S, V, DM, IDM>, Self::Extensions) {
        SearchBuilder::into_runtime_parts(self)
    }
}

/// Builds a local search phase from a move selector, an acceptor and a
/// forager, with no step limit.
pub fn local_search<S, M, MS, A, Fo>(
    move_selector: MS,
    acceptor: A,
    forager: Fo,
) -> LocalSearchPhase<S, M, SelectorCursorSource<MS>, A, Fo>
where
    S: PlanningSolution,
    M: Move<S> + 'static,
    MS: MoveSelector<S, M>,
    A: Acceptor<S>,
    Fo: LocalSearchForager<S, M>,
{
    LocalSearchPhase::new(move_selector, acceptor, forager, None)
}

#[cfg(test)]
mod tests;
