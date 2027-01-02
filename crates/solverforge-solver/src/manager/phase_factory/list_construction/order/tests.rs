use super::{ordered_elements, sort_observed, Pending, SourceElement, GENERATION_POLL_INTERVAL};

#[test]
fn pending_matches_restart_from_first_unplaced_source() {
    let width = GENERATION_POLL_INTERVAL * 3 + 1;
    let mut remaining: Vec<_> = (0..width * 2).rev().collect();
    let mut pending = Pending::new((0..width * 2).rev());
    // Build a long blocked prefix, commit inside it, then alternate between
    // its ends and fresh sources. Finish with a fully blocked pass.
    for winner in [width, width / 2, 0, width - 3, width + 1, 1, 0] {
        for &source in &remaining[..winner] {
            assert_eq!(pending.next(), Some(source));
            pending.defer(source);
        }
        assert_eq!(pending.next(), Some(remaining.remove(winner)));
        pending.committed();
    }
    for source in remaining {
        assert_eq!(pending.next(), Some(source));
        pending.defer(source);
    }
    assert_eq!(pending.next(), None);
}

#[test]
fn pending_allocates_only_for_peak_blocked_sources() {
    let mut pending = Pending::new(0..128);
    for source in 0..64 {
        assert_eq!(pending.next(), Some(source));
        pending.committed();
    }
    assert_eq!(pending.blocked.capacity(), 0);
    for source in (64..128).step_by(2) {
        assert_eq!(pending.next(), Some(source));
        pending.defer(source);
        assert_eq!(pending.next(), Some(source + 1));
        pending.committed();
        assert_eq!(pending.next(), Some(source));
        pending.committed();
    }
    assert_eq!(pending.blocked.len(), 1);
    assert_eq!(pending.next(), None);
}

struct Payload(i64);

fn rank(rows: &[Payload], stop_at: usize) -> (Option<Vec<usize>>, usize, usize) {
    let mut reads = 0;
    let mut polls = 0;
    let result = ordered_elements(
        rows.iter()
            .enumerate()
            .rev()
            .map(|(source_index, element)| SourceElement {
                source_index,
                element,
            }),
        |row| {
            reads += 1;
            row.0
        },
        || {
            polls += 1;
            polls == stop_at
        },
    );
    (result, reads, polls)
}

#[test]
fn small_ranking_keeps_boundary_polls_and_source_ties() {
    let rows: Vec<_> = (0..GENERATION_POLL_INTERVAL).map(|_| Payload(0)).collect();
    let (result, reads, polls) = rank(&rows, 0);
    assert_eq!(polls, 3);
    assert_eq!(reads, rows.len());
    assert!(result.unwrap().into_iter().eq(0..rows.len()));
}

#[test]
fn interrupted_source_ranking_retries_after_key_sort_and_extraction_stops() {
    let count = GENERATION_POLL_INTERVAL * 3 + 1;
    let rows: Vec<_> = (0..count)
        .map(|i| Payload([i64::MAX, 0, i64::MIN][i % 3]))
        .collect();
    let mut expected: Vec<_> = (0..count).collect();
    expected.sort_by_key(|&i| rows[i].0);

    // Locate extraction without assuming a particular number of heap levels.
    let mut keys: Vec<_> = (0..count).rev().map(|i| (rows[i].0, i)).collect();
    let mut sort_polls = 0;
    sort_observed(&mut keys, Ord::cmp, || {
        sort_polls += 1;
        false
    })
    .unwrap();
    let key_polls = count.div_ceil(GENERATION_POLL_INTERVAL);
    assert!(sort_polls > key_polls);
    for (stop_at, expected_reads) in [
        (2, GENERATION_POLL_INTERVAL),
        (key_polls + sort_polls / 2, count),
        (key_polls + sort_polls + 2, count),
    ] {
        assert_eq!(rank(&rows, stop_at), (None, expected_reads, stop_at));
        let (retry, reads, polls) = rank(&rows, 0);
        assert_eq!(retry.unwrap(), expected);
        assert_eq!(reads, count);
        assert_eq!(polls, key_polls * 2 + sort_polls);
    }
}
