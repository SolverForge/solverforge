use super::PendingOrder;

#[test]
fn newly_ready_entries_follow_survivors_even_after_the_tail_is_removed() {
    let mut ready = PendingOrder::new(vec![7, 3]);
    for (winner, added, expected) in [
        (3, &[5, 2][..], &[7, 5, 2][..]),
        (7, &[], &[5, 2]),
        (5, &[], &[2]),
        (2, &[8, 6], &[8, 6]),
    ] {
        let incoming = ready
            .sweep()
            .find(|&(_, source)| source == winner)
            .unwrap()
            .0;
        assert_eq!(ready.unlink(incoming), winner);
        for &source in added {
            ready.push(source);
        }
        assert!(ready
            .sweep()
            .map(|(_, source)| source)
            .eq(expected.iter().copied()));
    }
}

#[test]
fn regret_unlinks_winners_without_shifting_tied_sources() {
    let order = [17, 3, 25, 1, 9, 6];
    let mut pending = PendingOrder::new(order.into());
    let mut expected = order.to_vec();
    for winner in [3, 25, 6, 17, 1, 9] {
        let mut selected = None;
        let mut remaining = expected.iter();
        for (link, source) in pending.sweep() {
            assert_eq!(remaining.next(), Some(&source));
            if source == winner {
                selected = Some(link);
            }
        }
        assert_eq!(remaining.next(), None);
        let link = selected.unwrap();
        let before = pending.next.clone();
        assert_eq!(pending.unlink(link), winner);
        assert_eq!(pending.sources, order);
        for (index, old) in before.into_iter().enumerate() {
            assert_eq!(pending.next[index] != old, index == link);
        }
        expected.retain(|&source| source != winner);
        assert_eq!(pending.is_empty(), expected.is_empty());
    }
}

#[test]
fn regret_initializes_only_visited_links_before_interruption() {
    let mut pending = PendingOrder::new((0..4096).collect());
    assert_eq!(pending.sweep().nth(2), Some((2, 2)));
    assert_eq!(pending.next, [0, 1, 2, 3]);
    assert!(pending.sweep().map(|(_, source)| source).eq(0..4096));
}
