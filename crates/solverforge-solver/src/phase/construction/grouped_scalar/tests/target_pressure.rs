use super::*;

#[test]
fn interrupted_ranking_reuses_storage_and_reprices_the_entire_row() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let plan = Plan {
        values: vec![None],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let group = binding();
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut support = FastMap::default();
    let mut values: Vec<_> = (0..64).rev().collect();
    let storage = values.as_ptr();
    let mut polls = 0;
    assert!(state
        .sort_values_by_target_pressure(&support, &group, &plan, 0, &mut values, &mut || {
            polls += 1;
            polls == 2
        })
        .is_none());
    assert!(values.is_empty());
    let scratch = state.target_keys.as_ptr();
    assert!(state.target_keys.capacity() >= 64);
    for first in [11, 42] {
        support.clear();
        support.insert(first, 1);
        values.clear();
        values.extend((0..64).rev());
        READS.store(0, Ordering::Relaxed);
        state
            .sort_values_by_target_pressure(&support, &group, &plan, 0, &mut values, &mut || false)
            .unwrap();
        assert_eq!(READS.load(Ordering::Relaxed), 64);
        assert_eq!(values.as_ptr(), storage);
        assert_eq!(state.target_keys.as_ptr(), scratch);
        assert!(values
            .iter()
            .copied()
            .eq(std::iter::once(first).chain((0..64).rev().filter(|&v| v != first))));
    }
}

#[test]
fn interrupted_heap_extraction_discards_partial_order_and_reuses_keys() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let plan = Plan {
        values: vec![None],
        key_epoch: 0,
        sequence_reads: &READS,
        capacity_reads: &READS,
    };
    let group = binding();
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut support = FastMap::default();
    let n = 2 * crate::phase::control::GENERATION_POLL_INTERVAL;
    let source = || (0..n).rev().map(|i| i % 37);
    let mut values: Vec<_> = source().collect();
    let mut polls = 0;
    assert!(state
        .sort_values_by_target_pressure(&support, &group, &plan, 0, &mut values, &mut || {
            polls += 1;
            polls == 4
        })
        .is_none());
    assert!(values.is_empty());
    let keys = state.target_keys.as_ptr();
    support.insert(11, 1);
    values.extend(source());
    state
        .sort_values_by_target_pressure(&support, &group, &plan, 0, &mut values, &mut || false)
        .unwrap();
    assert_eq!(keys, state.target_keys.as_ptr());
    assert!(values.into_iter().eq(source()
        .filter(|&v| v == 11)
        .chain(source().filter(|&v| v != 11))));
}
