//! Canonical typed/dynamic scalar neighborhood leaf kernel.
//!
//! A compiled leaf stores one declaration index and one family spec. It produces
//! owned recipes through one streamed cursor; typed public selectors only
//! project move payloads and never enumerate candidates independently.

#[cfg(test)]
mod adapter;
mod cursor;
mod r#move;
pub(crate) mod spec;

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
pub(crate) use adapter::{
    dynamic_slot, emit_dynamic_scalar_change_move, emit_dynamic_scalar_swap_move,
    RuntimeScalarFacadeCursor,
};
pub(crate) use cursor::ScalarNeighborhoodStreamState;
pub(crate) use cursor::{RuntimeScalarNeighborhoodCursor, ScalarNeighborhoodLeaf};
pub(crate) use r#move::{RuntimeScalarMove, RuntimeScalarMoveUndo};
pub(crate) use spec::ScalarNeighborhoodKind;
