//! Layout guard: cursors store and move candidates by value, so a list move
//! must not grow back to nested inline buffers, and the compiled carrier must
//! be no larger than its largest leaf move.

use std::mem::size_of;

use crate::heuristic::r#move::list_kernel::RuinSources;
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;
use crate::runtime::compiler::executor::list_leaf::r#move::RuntimeListMove;
use crate::runtime::compiler::executor::local_search::RuntimeNeighborhoodMove;

use super::support::ListPlan;

#[test]
fn list_move_carrier_stays_flat() {
    assert!(size_of::<RuinSources>() <= 160);
    let size = size_of::<RuntimeListMove<'static, ListPlan, usize, Meter, Meter>>();
    assert!(size <= 280, "list move grew to {size} bytes");
    assert!(
        size_of::<RuntimeNeighborhoodMove<'static, ListPlan, usize, Meter, Meter>>()
            <= size_of::<RuntimeListMove<'static, ListPlan, usize, Meter, Meter>>() + 8
    );
}
