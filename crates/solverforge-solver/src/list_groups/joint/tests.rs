use super::*;

#[test]
fn wide_setup_stops_before_the_first_trial_with_or_without_ranking() {
    for shortlist in [None, NonZeroU8::new(1)] {
        let mut polls = 0;
        let search = JointPlacements::search_controlled(
            &[3, 5],
            4096,
            |_| 2,
            JointBounds::from_config(None, shortlist),
            None,
            &mut polls,
            |calls| {
                *calls += 1;
                *calls != 17
            },
            |_, _, _, _| -> Placement<usize> { panic!("scored after interruption") },
        );
        assert_eq!(search, JointSearch::Interrupted);
        assert_eq!(polls, 17);
    }
}

#[test]
fn interruption_during_successor_setup_discards_the_provisional_winner() {
    // An unrestricted successor retains the long prefix. A contiguous one
    // carries through the entire group and rebuilds the suffix from zero.
    for (distance, stop) in [
        (None, 17),
        (NonZeroU8::new(1), 17),
        (NonZeroU8::new(1), 4113),
    ] {
        let mut after_trial = None;
        let mut trials = 0;
        let search = JointPlacements::search_controlled(
            &[2],
            4096,
            |_| 1,
            JointBounds::from_config(distance, None),
            None,
            &mut after_trial,
            |calls| {
                if let Some(n) = calls {
                    *n += 1;
                    return *n != stop;
                }
                true
            },
            |calls, _, positions, _| {
                trials += 1;
                assert_eq!(trials, 1);
                assert!(positions.iter().copied().eq(0..4096));
                *calls = Some(0);
                Placement::Scored(42)
            },
        );
        assert_eq!(search, JointSearch::Interrupted);
        assert_eq!(after_trial, Some(stop));
        assert_eq!(trials, 1);
    }
}

#[test]
fn controlled_cursor_distinguishes_interruption_from_exhaustion_and_restarts_in_order() {
    let mut cursor = JointPlacements::new_controlled(8, 2, Some(0), || true).unwrap();
    assert!(cursor.next_controlled(|| true).unwrap().is_some());
    let mut polls = 0;
    assert_eq!(
        cursor.next_controlled(|| {
            polls += 1;
            polls != 11
        }),
        Err(())
    );
    assert_eq!(polls, 11);

    let mut retry = JointPlacements::new_controlled(8, 2, Some(0), || true).unwrap();
    for start in 0..=2 {
        let positions = retry.next_controlled(|| true).unwrap().unwrap();
        assert!(positions.iter().copied().eq(start..start + 8));
    }
    assert_eq!(retry.next_controlled(|| true), Ok(None));
}
