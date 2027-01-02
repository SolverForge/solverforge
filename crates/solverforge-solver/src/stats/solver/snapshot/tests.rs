use std::time::Duration;

use super::SolverStats;

#[test]
fn finished_totals_are_borrowed_but_published_snapshots_are_independent() {
    let mut stats = SolverStats::default();
    stats.begin_phase("Construction");
    stats.record_selector_generated_with_label(1, "change", 3, Duration::ZERO);
    stats.record_move_kind_generated("change");
    stats.end_phase();
    assert!(std::ptr::eq(&*stats.snapshot_totals(), &stats.folded));

    let first = stats.snapshot();
    stats.begin_phase("Search");
    stats.record_selector_generated(1, 2, Duration::ZERO);
    stats.record_move_kind_generated("change");
    let live = stats.snapshot_without_applied_move_trace();
    stats.end_phase();
    let done = stats.snapshot();

    assert_eq!(first.selector_telemetry[0].moves_generated, 3);
    assert_eq!(first.move_telemetry[0].moves_generated, 1);
    assert_eq!(live.selector_telemetry[0].selector_label, "change");
    assert_eq!(live.selector_telemetry[0].moves_generated, 5);
    assert_eq!(live.move_telemetry[0].moves_generated, 2);
    assert_eq!(live.selector_telemetry, done.selector_telemetry);
    assert_eq!(live.move_telemetry, done.move_telemetry);
}
