use super::*;

#[test]
fn only_numeric_ranges_skip_short_candidate_sorting() {
    let mut values = Vec::with_capacity(GENERATION_POLL_INTERVAL);
    let storage = values.as_ptr();
    let range = || CandidateValues::Range(3..3 + GENERATION_POLL_INTERVAL);
    fill_short_candidates(range(), &mut values, true, |_| {
        panic!("sorted numeric range")
    });
    assert!(values.iter().copied().eq(range()));

    values.clear();
    fill_short_candidates(range(), &mut values, false, |v| v.reverse());
    assert!(values.iter().rev().copied().eq(range()));

    values.clear();
    let slice = [4, 1, 4, 2];
    fill_short_candidates(CandidateValues::Slice(&slice), &mut values, true, |v| {
        v.sort_unstable();
    });
    assert_eq!(values, [1, 2, 4, 4]);
    assert_eq!(values.as_ptr(), storage);
}

#[test]
fn recursive_carrier_fits_six_words() {
    assert!(size_of::<Alternatives>() <= 6 * size_of::<usize>());
    assert!(size_of::<Option<Alternatives>>() <= 6 * size_of::<usize>());
}

#[test]
fn tiny_and_spilled_slices_preserve_duplicates_and_key_visits() {
    let input = [usize::MAX, 4, 1, 4, 7];
    for numeric in [true, false] {
        for len in 0..=input.len() {
            let slice = &input[..len];
            let mut visits = Vec::new();
            let mut ordered = Alternatives::ordered(
                CandidateValues::Slice(slice),
                numeric,
                |value| {
                    visits.push(value);
                    match value {
                        4 => None,
                        7 => Some(i64::MAX),
                        _ => Some(i64::MIN),
                    }
                },
                || panic!("short slice polled"),
            )
            .unwrap();
            assert_eq!(visits.as_slice(), if numeric { &[][..] } else { slice });
            assert_eq!(matches!(ordered, Alternatives::Inline { .. }), len <= 4);
            let expected: &[usize] = match (numeric, len) {
                (_, 0) => &[],
                (_, 1) => &[usize::MAX],
                (_, 2) => &[4, usize::MAX],
                (true, 3) => &[1, 4, usize::MAX],
                (true, 4) => &[1, 4, 4, usize::MAX],
                (true, 5) => &[1, 4, 4, 7, usize::MAX],
                (false, 3) => &[4, 1, usize::MAX],
                (false, 4) => &[4, 4, 1, usize::MAX],
                (false, 5) => &[4, 4, 1, usize::MAX, 7],
                _ => unreachable!(),
            };
            assert!(ordered.by_ref().eq(expected.iter().copied()));
            assert_eq!(ordered.next(), None);
        }
    }
}

#[test]
fn huge_ranges_stream_numeric_and_cancel_keyed_at_first_poll() {
    let range = || CandidateValues::Range(0..usize::MAX);
    let numeric = Alternatives::ordered(range(), true, |_| panic!(), || panic!()).unwrap();
    assert!(matches!(numeric, Alternatives::Range(_)));
    assert!(numeric.take(3).eq(0..3));

    let mut visits = 0;
    let keyed = Alternatives::ordered(
        range(),
        false,
        |_| {
            visits += 1;
            None
        },
        || true,
    );
    assert!(keyed.is_none());
    assert_eq!(visits, GENERATION_POLL_INTERVAL);
}
