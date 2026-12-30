use std::fmt;
use std::sync::Arc;

use crate::stats::CandidateTraceIdentity;

/// Host-owned numeric metadata for one already-generated move.
///
/// The compiled selector invokes this only for `sorted` or `probabilistic`
/// order. The callback sees the same canonical logical identity used by the
/// candidate trace, so native and host-language models rank identical move
/// coordinates without rebuilding or executing a second selector.
pub trait RuntimeCandidateMetric<S>: Send + Sync {
    /// Returns the metric value of `candidate` against `solution`; selector
    /// ordering ranks candidates by it.
    fn measure(&self, solution: &S, candidate: &CandidateTraceIdentity) -> f64;
}

/// A named [`RuntimeCandidateMetric`] that selector configuration refers to
/// by name.
pub struct RuntimeCandidateMetricBinding<S> {
    name: Arc<str>,
    metric: Arc<dyn RuntimeCandidateMetric<S>>,
}

impl<S> RuntimeCandidateMetricBinding<S> {
    /// Binds `metric` under `name`.
    ///
    /// # Errors
    ///
    /// Returns an error when `name` is empty.
    pub fn new(
        name: impl Into<Arc<str>>,
        metric: Arc<dyn RuntimeCandidateMetric<S>>,
    ) -> Result<Self, String> {
        let name = name.into();
        if name.is_empty() {
            return Err("candidate metric name must not be empty".to_string());
        }
        Ok(Self { name, metric })
    }

    /// The metric's name.
    pub fn name(&self) -> &str {
        self.name.as_ref()
    }

    /// Measures `candidate` against `solution` with the bound metric.
    pub fn measure(&self, solution: &S, candidate: &CandidateTraceIdentity) -> f64 {
        self.metric.measure(solution, candidate)
    }
}

impl<S> Clone for RuntimeCandidateMetricBinding<S> {
    fn clone(&self) -> Self {
        Self {
            name: Arc::clone(&self.name),
            metric: Arc::clone(&self.metric),
        }
    }
}

impl<S> fmt::Debug for RuntimeCandidateMetricBinding<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeCandidateMetricBinding")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The set of candidate metrics a model declares, looked up by name.
pub struct RuntimeCandidateMetricRegistry<S> {
    metrics: Vec<RuntimeCandidateMetricBinding<S>>,
}

impl<S> Clone for RuntimeCandidateMetricRegistry<S> {
    fn clone(&self) -> Self {
        Self {
            metrics: self.metrics.clone(),
        }
    }
}

impl<S> fmt::Debug for RuntimeCandidateMetricRegistry<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.metrics.iter().map(RuntimeCandidateMetricBinding::name))
            .finish()
    }
}

/// Coordinate in the immutable registry frozen with a selector graph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CandidateMetricId(usize);

impl<S> RuntimeCandidateMetricRegistry<S> {
    /// Builds a registry from `metrics`.
    ///
    /// # Errors
    ///
    /// Returns an error when two metrics share a name.
    pub fn new(metrics: Vec<RuntimeCandidateMetricBinding<S>>) -> Result<Self, String> {
        for (index, metric) in metrics.iter().enumerate() {
            if metrics[..index]
                .iter()
                .any(|existing| existing.name() == metric.name())
            {
                return Err(format!(
                    "candidate metric `{}` is declared more than once",
                    metric.name()
                ));
            }
        }
        Ok(Self { metrics })
    }

    /// The metric named `name`, if declared.
    pub fn get(&self, name: &str) -> Option<&RuntimeCandidateMetricBinding<S>> {
        self.id(name).map(|id| self.binding(id))
    }

    pub(crate) fn id(&self, name: &str) -> Option<CandidateMetricId> {
        self.metrics
            .iter()
            .position(|metric| metric.name() == name)
            .map(CandidateMetricId)
    }

    pub(crate) fn binding(&self, id: CandidateMetricId) -> &RuntimeCandidateMetricBinding<S> {
        &self.metrics[id.0]
    }
}

impl<S> Default for RuntimeCandidateMetricRegistry<S> {
    fn default() -> Self {
        Self {
            metrics: Vec::new(),
        }
    }
}
