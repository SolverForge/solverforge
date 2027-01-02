use std::time::Duration;

use super::SolverStats;

#[test]
fn finished_totals_are_borrowed_but_published_snapshots_are_independent() {
    let mut stats = SolverStats::default();
    stats.begin_phase("Construction");
    stats.record_selector_generated_with_label(1, "change", 3, Duration::ZERO);
    stats.record_move_kind_generated("change");
    stats.end_phase();
    assert!(std::ptr::eq(&*stats.snapshot_totals(true), &stats.folded));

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

#[test]
fn finished_stats_hand_over_entries_without_copying_them() {
    for running in [false, true] {
        let mut stats = SolverStats::default();
        stats.begin_phase("Construction");
        stats.record_selector_generated_with_label(1, "change", 3, Duration::ZERO);
        stats.record_move_kind_generated("change");
        stats.end_phase();
        stats.begin_phase("Search");
        stats.record_selector_generated(1, 2, Duration::ZERO);
        stats.record_move_kind_generated("swap");
        stats.record_move_kind_applied("swap", 1.0);
        if !running {
            stats.end_phase();
        }

        let copied = stats.snapshot();
        let label = stats.folded.selector_telemetry()[0].selector_label.as_ptr();
        let moved = stats.into_snapshot();

        assert_eq!(moved.selector_telemetry[0].selector_label.as_ptr(), label);
        assert_eq!(moved.selector_telemetry, copied.selector_telemetry);
        assert_eq!(moved.move_telemetry, copied.move_telemetry);
        assert_eq!(moved.moves_generated, copied.moves_generated);
        assert_eq!(moved.phases.len(), 2);
        assert_eq!(moved.phases[1].moves_generated, 2);
    }
}

#[test]
fn folding_moves_labels_and_freezes_phase_improvements() {
    let mut stats = SolverStats::default();
    stats.begin_phase("Construction");
    stats.record_selector_generated(2, 1, Duration::ZERO);
    stats.record_move_kind_evaluated("swap", std::cmp::Ordering::Greater);
    stats.record_move_kind_applied("swap", 2.0);
    let first = stats.phase().unwrap().selector_telemetry().as_ptr();
    stats.end_phase();
    assert_eq!(stats.folded.selector_telemetry().as_ptr(), first);
    stats.begin_phase("Search");
    let label = String::from("swap");
    let origin = label.as_ptr();
    stats.record_selector_generated_with_label(2, label, 3, Duration::ZERO);
    stats.record_move_kind_generated("swap");
    stats.end_phase();
    let telemetry = stats.into_snapshot();
    assert_eq!(
        telemetry.selector_telemetry[0].selector_label.as_ptr(),
        origin
    );
    assert_eq!(telemetry.selector_telemetry[0].moves_generated, 4);
    assert_eq!(telemetry.phases[0].moves_score_improving, 1);
    assert_eq!(telemetry.phases[0].moves_applied_improving, 1);
    assert_eq!(telemetry.phases[1].moves_score_improving, 0);
    assert_eq!(telemetry.phases[1].moves_applied_improving, 0);
}
