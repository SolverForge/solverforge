//! Layout guard: cursors store and move list candidates by value, so a list
//! move must not grow back to nested inline buffers.

use std::mem::size_of;

use crate::heuristic::r#move::list_kernel::RuinSources;
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
use crate::runtime::compiler::executor::list_leaf::r#move::RuntimeListMove;

use super::support::ListPlan;

#[test]
fn list_move_carrier_stays_flat() {
    assert!(size_of::<RuinSources>() <= 160);
    assert!(size_of::<RuntimeListMove<'static, ListPlan, usize, Meter, Meter>>() <= 280);
}
