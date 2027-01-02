use super::{panic_payload_to_string, SolverPanicPayload};

mod payload_ownership;

#[test]
fn retained_failure_uses_foreign_runtime_message() {
    let payload = SolverPanicPayload::new("foreign traceback", 41_u8);
    assert_eq!(
        panic_payload_to_string(Box::new(payload)),
        "foreign traceback"
    );
}

#[test]
fn foreign_runtime_payload_remains_owned() {
    let payload = SolverPanicPayload::new("foreign traceback", 41_u8);
    let (message, payload) = payload.into_parts();
    assert_eq!(message, "foreign traceback");
    assert_eq!(*payload.downcast::<u8>().expect("u8 payload"), 41);
}

#[test]
fn job_hands_over_the_original_termination_once() {
    use super::{JobSlot, SolverRuntime};
    use crate::test_utils::TestSolution;
    use solverforge_config::{SolverConfig, SolverConfigOverride, TerminationConfig};

    static SLOT: JobSlot<TestSolution> = JobSlot::new();
    let runtime = SolverRuntime::new(0, &SLOT);
    let limit = String::from("100");
    let original = limit.as_ptr();
    SLOT.record.lock().unwrap().config_override =
        Some(SolverConfigOverride::with_termination(TerminationConfig {
            best_score_limit: Some(limit),
            ..Default::default()
        }));
    let effective = runtime.apply_config_override(SolverConfig::default());
    assert_eq!(
        effective
            .termination
            .as_ref()
            .unwrap()
            .best_score_limit
            .as_ref()
            .unwrap()
            .as_ptr(),
        original
    );
    assert!(SLOT.record.lock().unwrap().config_override.is_none());
}
