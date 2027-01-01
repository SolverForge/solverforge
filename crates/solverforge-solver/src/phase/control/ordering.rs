use super::GENERATION_POLL_INTERVAL;
use std::cmp::Ordering;

// Callers retain the scratch but must discard its partial order on interruption.
// Include the original ordinal in the key when equal ranks must stay stable.
pub(crate) fn sort_observed<T>(
    rows: &mut [T],
    mut compare: impl FnMut(&T, &T) -> Ordering,
    mut stopped: impl FnMut() -> bool,
) -> Option<()> {
    if rows.len() <= GENERATION_POLL_INTERVAL {
        rows.sort_unstable_by(compare);
        return Some(());
    }
    // One in-place heap, with a stop check every bounded number of levels
    // during both heap construction and extraction. No second row buffer.
    let mut remaining = 0;
    let mut sift = |heap: &mut [T], mut root: usize| {
        while root < heap.len() / 2 {
            if remaining == 0 {
                if stopped() {
                    return None;
                }
                remaining = GENERATION_POLL_INTERVAL / 2;
            }
            remaining -= 1;
            let mut child = root * 2 + 1;
            if child + 1 < heap.len() && compare(&heap[child], &heap[child + 1]).is_lt() {
                child += 1;
            }
            if !compare(&heap[root], &heap[child]).is_lt() {
                break;
            }
            heap.swap(root, child);
            root = child;
        }
        Some(())
    };
    for root in (0..rows.len() / 2).rev() {
        sift(rows, root)?;
    }
    for end in (1..rows.len()).rev() {
        rows.swap(0, end);
        sift(&mut rows[..end], 0)?;
    }
    Some(())
}

#[cfg(test)]
mod tests;
