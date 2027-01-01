//! Pillar selector for selecting groups of entities with the same variable value.
//!
//! A pillar is a group of entities that share the same planning variable value.
//! Pillar moves operate on entire pillars, changing or swapping all entities
//! in the pillar atomically.

/// Rows sharing one value in a single scalar slot, in canonical row order.
#[derive(Debug)]
pub(super) struct Pillar<V> {
    pub(super) shared_value: V,
    pub(super) rows: Vec<usize>,
}

/// Configuration for sub-pillar selection.
#[derive(Debug, Clone)]
pub(crate) struct SubPillarConfig {
    /// Whether sub-pillar selection is enabled.
    pub enabled: bool,
    /// Minimum size of a sub-pillar (default: 1).
    pub minimum_size: usize,
    /// Maximum size of a sub-pillar (default: usize::MAX).
    pub maximum_size: usize,
}

impl Default for SubPillarConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            minimum_size: 1,
            maximum_size: usize::MAX,
        }
    }
}

impl SubPillarConfig {
    pub(crate) fn none() -> Self {
        Self::default()
    }
}
