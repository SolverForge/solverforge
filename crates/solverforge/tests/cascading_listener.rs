//! Generated listeners visit the live list in order without allocating a snapshot.

use solverforge::__internal::PlanningSolution;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

#[path = "cascading_listener/mod.rs"]
mod domain;
use domain::{Plan, Route, Stop};

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: allocation and deallocation forward unchanged to the same allocator.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|count| count.set(count.get() + 1));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn listener_follows_current_order_before_aggregation_without_allocating() {
    let mut plan = Plan {
        routes: vec![Route {
            id: 0,
            stops: vec![2, 0, 1],
            total: 0,
        }],
        stops: (0..3)
            .map(|id| Stop {
                id,
                previous: None,
                elapsed: 0,
            })
            .collect(),
        score: None,
    };
    ALLOCATIONS.set(0);
    plan.update_all_shadows();
    assert_eq!(ALLOCATIONS.get(), 0);
    assert_eq!([0, 1, 2].map(|i| plan.stops[i].elapsed), [4, 6, 3]);
    assert_eq!(plan.routes[0].total, 13);

    plan.routes[0].stops.rotate_left(1);
    ALLOCATIONS.set(0);
    plan.update_entity_shadows(0, 0);
    assert_eq!(ALLOCATIONS.get(), 0);
    assert_eq!([0, 1, 2].map(|i| plan.stops[i].elapsed), [1, 3, 6]);
    assert_eq!(plan.routes[0].total, 10);
}
