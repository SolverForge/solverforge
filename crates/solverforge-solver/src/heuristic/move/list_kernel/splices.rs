use solverforge_scoring::ListSplice;

#[cfg(test)]
mod tests;

pub(super) fn relocate(
    source: usize,
    start: usize,
    len: usize,
    destination: usize,
    position: usize,
) -> [ListSplice; 2] {
    // The insertion index is measured after removal, but both cuts describe the old list.
    let cut = if source == destination && position > start {
        position + len
    } else {
        position
    };
    exchange((source, start, len), (destination, cut, 0))
}

pub(super) fn exchange(
    (first, left, a): (usize, usize, usize),
    (second, right, b): (usize, usize, usize),
) -> [ListSplice; 2] {
    let mut cuts = [
        ListSplice {
            owner: first,
            start: left,
            removed: a,
            inserted: b,
        },
        ListSplice {
            owner: second,
            start: right,
            removed: b,
            inserted: a,
        },
    ];
    if first == second && left > right {
        cuts.swap(0, 1);
    }
    cuts
}
