use super::*;

#[test]
fn union_bounds_discovery_while_earlier_winners_survive_rejections() {
    let mut cursor = ResourceVecUnionMoveCursor::new(
        vec![
            ResourceTestCursor::new(0..2048, Rc::default(), "a"),
            ResourceTestCursor::new(2048..4096, Rc::default(), "b"),
        ],
        UnionSelectionOrder::RoundRobin,
        MoveStreamContext::default(),
        vec![1, 1],
    );
    let mut director = TestDirector::new();
    let mut reasons = Vec::new();
    for i in 0..4096 {
        let id = cursor
            .next_candidate_with_resources(&mut director, &mut reasons)
            .unwrap();
        assert_eq!(id.index(), i);
        assert_eq!(cursor.selector_index(id), Some(i % 2));
        if !matches!(i, 1 | 6 | 1025) {
            assert!(cursor.release_candidate(id));
        }
        if i == 1024 {
            assert_eq!(cursor.take_candidate(CandidateId::new(1)), TestMove(2048));
        }
    }
    assert!(cursor.discovered.suffix.capacity() <= 16);
    assert!(cursor.candidate(CandidateId::new(1)).is_none());
    assert!(!cursor.release_candidate(CandidateId::new(5)));
    assert_eq!(
        cursor.take_candidate(CandidateId::new(1025)),
        TestMove(2560)
    );
    assert_eq!(cursor.take_candidate(CandidateId::new(6)), TestMove(3));
}

#[test]
fn equal_union_retains_only_width_and_matches_explicit_unit_draws() {
    for order in [
        UnionSelectionOrder::Sequential,
        UnionSelectionOrder::RoundRobin,
        UnionSelectionOrder::RotatingRoundRobin,
        UnionSelectionOrder::Random,
        UnionSelectionOrder::StratifiedRandom,
    ] {
        let fixed = FixedWeights::default();
        let equal =
            resolve_union_weights(UnionWeighting::Equal, &fixed, 4, &[], |_| unreachable!());
        assert!(matches!(equal, UnionWeights::Equal(4)));
        let drain = |weights: UnionWeights<'_>| {
            let mut scheduler =
                UnionScheduler::new(4, order, MoveStreamContext::default(), weights);
            let mut remaining = [2usize, 0, 7, 3];
            std::iter::from_fn(|| {
                scheduler.next_child(4, |i| {
                    remaining[i] = remaining[i].checked_sub(1)?;
                    Some(CandidateId::new(remaining[i]))
                })
            })
            .collect::<Vec<_>>()
        };
        let actual = drain(equal);
        assert_eq!(actual.len(), 12);
        assert_eq!(actual, drain(UnionWeights::Owned(vec![1; 4])));
    }
}

#[test]
fn dense_child_zero_needs_no_discovery_table() {
    let mut cursor = ResourceVecUnionMoveCursor::new(
        vec![ResourceTestCursor::new(0..512, Rc::default(), "leaf")],
        UnionSelectionOrder::Sequential,
        MoveStreamContext::default(),
        vec![1],
    );
    let mut director = TestDirector::new();
    let mut reasons = Vec::new();
    for i in 0..512 {
        let id = cursor
            .next_candidate_with_resources(&mut director, &mut reasons)
            .unwrap();
        assert_eq!(id.index(), i);
        assert_eq!(cursor.selector_index(id), Some(0));
        assert_eq!(cursor.selector_index(CandidateId::new(i + 1)), None);
        assert!(cursor.candidate(CandidateId::new(i + 1)).is_none());
        if i % 2 == 0 {
            assert!(cursor.release_candidate(id));
            assert!(!cursor.release_candidate(id));
        }
    }
    assert_eq!(cursor.take_candidate(CandidateId::new(511)), TestMove(511));
    assert_eq!(cursor.take_candidate(CandidateId::new(1)), TestMove(1));
    assert_eq!(cursor.take_discovered_pool().capacity(), 0);
}

#[test]
fn sparse_child_ids_and_later_children_keep_their_own_ids() {
    let mut cursor = ResourceVecUnionMoveCursor::new(
        vec![
            ResourceTestCursor::new([10, 11, 12, 13], Rc::default(), "a"),
            ResourceTestCursor::new([20], Rc::default(), "b"),
        ],
        UnionSelectionOrder::Sequential,
        MoveStreamContext::default(),
        vec![1, 1],
    );
    let mut director = TestDirector::new();
    let mut reasons = Vec::new();
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut reasons)
        .unwrap();
    cursor.child_cursors_mut()[0].inner.next_index += 1;
    for (i, leaf) in [(1, 0), (2, 0), (3, 1)] {
        let id = cursor
            .next_candidate_with_resources(&mut director, &mut reasons)
            .unwrap();
        assert_eq!(id.index(), i);
        assert_eq!(cursor.selector_index(id), Some(leaf));
    }
    assert_eq!(cursor.take_candidate(CandidateId::new(3)), TestMove(20));
    assert_eq!(cursor.take_candidate(CandidateId::new(1)), TestMove(12));
    assert_eq!(cursor.take_candidate(first), TestMove(10));
    assert!(cursor.release_candidate(CandidateId::new(2)));
    assert_eq!(cursor.discovered.suffix.len(), 3);
    assert!(cursor.take_discovered_pool().is_empty());
}

#[test]
fn ordinary_union_only_maps_the_suffix_after_switching_children() {
    let mut cursor = VecUnionMoveCursor::new(
        vec![TestCursor::new([1, 2]), TestCursor::new([3])],
        UnionSelectionOrder::Sequential,
        MoveStreamContext::default(),
        vec![1, 1],
    );
    let solution = TestSolution { score: None };
    let first = cursor.next_candidate(&solution).unwrap();
    let second = cursor.next_candidate(&solution).unwrap();
    assert_eq!(cursor.discovered.suffix.capacity(), 0);
    let third = cursor.next_candidate(&solution).unwrap();
    assert_eq!(cursor.discovered.suffix.len(), 1);
    assert_eq!(cursor.selector_index(third), Some(1));
    assert_eq!(cursor.selector_index(second), Some(0));
    assert_eq!(cursor.take_candidate(third), TestMove(3));
    assert!(cursor.release_candidate(second));
    assert_eq!(cursor.take_candidate(first), TestMove(1));
}
