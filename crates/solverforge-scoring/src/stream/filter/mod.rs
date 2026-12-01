//! Zero-erasure filter composition for constraint streams.
//!
//! Filters are composed at compile time using nested generic types,
//! avoiding dynamic dispatch and Arc allocations.

mod adapters;
mod composition;
mod traits;
mod wrappers;

pub use adapters::{
    PairFilter, QuadAsPentaFilter, SelfJoinRowFilter, TriAsBiFilter, TriAsQuadFilter, UniBiFilter,
    UniLeftBiFilter, UniPairFilter,
};
pub use composition::{AndBiFilter, AndPentaFilter, AndQuadFilter, AndTriFilter, AndUniFilter};
pub use traits::{BiFilter, PentaFilter, QuadFilter, TriFilter, UniFilter};
pub use wrappers::{FnBiFilter, FnPentaFilter, FnQuadFilter, FnTriFilter, FnUniFilter, TrueFilter};

#[cfg(test)]
mod tests;
