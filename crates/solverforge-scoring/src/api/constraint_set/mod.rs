//! Monomorphized constraint set for zero-erasure incremental scoring.

mod blanket;
mod chain;
mod edit_coupling;
mod incremental;
mod metadata;
mod tuple;
mod weighting;

#[cfg(test)]
mod tests;

pub use chain::{ConstraintSetChain, ConstraintSetSource, OrderedConstraintSetChain};
pub use edit_coupling::{EditCoupling, ListField};
pub use incremental::{ConstraintSet, IncrementalConstraint, SingleConstraint};
pub use metadata::{ConstraintMetadata, ConstraintResult};
pub(crate) use weighting::{scale_contribution, scale_contribution_parts};
