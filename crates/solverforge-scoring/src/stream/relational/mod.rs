//! Typed relational row machinery for the common operator tree.
//!
//! Stable generational identities, dense swap_remove storage, borrowed row
//! shapes, concrete index strategies, and the operator protocol. Scoring
//! terminals live under `constraint::relational`. Nothing here introduces a
//! public erased graph API: every type is concrete and monomorphized.

pub(crate) mod count_state;
mod handle_map;
pub(crate) mod hash;
mod identity;
pub(crate) mod index;
mod key_table;
pub(crate) mod keyed_plan;
pub(crate) mod leaf_collector;
pub mod operator;
mod row;
mod storage;
mod tuple_collector;
#[doc(hidden)]
pub use tuple_collector::TupleCollector;
pub mod view_plan;

pub(crate) use handle_map::HandleMap;
pub(crate) use hash::{FastMap, FastSet};
#[doc(hidden)]
pub use identity::RowHandle;
pub(crate) use identity::{BindingId, JoinedIdentity};
pub(crate) use index::HashIndex;
pub(crate) use key_table::{hash_key, KeyTable};
#[allow(unused_imports)]
pub(crate) use row::Row;
pub use row::{Concat, Leaf};
pub(crate) use storage::DenseRowStore;
pub use view_plan::{EntityKey, GroupEqualPlan, GroupLeft, GroupRight, ViewKey};
