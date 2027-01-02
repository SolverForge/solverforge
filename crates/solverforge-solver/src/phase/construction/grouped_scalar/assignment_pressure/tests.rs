use super::take_pressure_rows;

#[test]
fn mixed_pressure_orders_reuse_both_buffers_in_either_opening_order() {
    let optional = Vec::with_capacity(8);
    let all = Vec::with_capacity(128);
    let small = optional.as_ptr();
    let large = all.as_ptr();
    let mut pool = vec![optional, all];

    assert_eq!(take_pressure_rows(&mut pool, 0).capacity(), 0);
    let short = take_pressure_rows(&mut pool, 8);
    let long = take_pressure_rows(&mut pool, 128);
    assert_eq!(short.as_ptr(), small);
    assert_eq!(long.as_ptr(), large);

    pool.extend([long, short]);
    let long = take_pressure_rows(&mut pool, 128);
    let short = take_pressure_rows(&mut pool, 8);
    assert_eq!(long.as_ptr(), large);
    assert_eq!(short.as_ptr(), small);
}
