use std::hash::{Hash, Hasher};

use smallvec::SmallVec;
use solverforge_core::fast_hash::{FastHasher, FastMap};

use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};

type EditKey = (usize, usize, usize, Option<usize>);

fn edit_key<S>(edit: &CompoundScalarEdit<'_, S>) -> EditKey {
    (
        edit.descriptor_index,
        edit.entity_index,
        edit.variable_index,
        edit.to_value,
    )
}

// Scoped to one trial. Equal multisets at the same arena offset cancel
// from both sides of every longer comparison, even when reordered.
#[derive(Default)]
struct MatchedPrefix {
    offset: usize,
    end: usize,
    #[cfg(test)]
    compared: usize,
}

#[derive(Default)]
pub(in super::super) struct AssignmentMoveIndex {
    arena: Vec<EditKey>,
    starts: FastMap<(usize, u64), SmallVec<[usize; 1]>>,
}

#[derive(Default)]
pub(in super::super) struct PrefixScan {
    start: usize,
    read: usize,
    kept: usize,
    processed: usize,
    fingerprint: u64,
    matched: MatchedPrefix,
}

impl AssignmentMoveIndex {
    pub(in super::super) fn clear(&mut self) {
        self.starts.clear();
        self.arena.clear();
    }

    #[cfg(test)]
    pub(in super::super) fn retain_unique<S>(
        &mut self,
        candidate: &mut CompoundScalarMove<'_, S>,
    ) -> bool {
        self.scan(candidate, &mut self.begin(), || false).unwrap()
    }

    pub(in super::super) fn begin(&self) -> PrefixScan {
        PrefixScan {
            start: self.arena.len(),
            ..Default::default()
        }
    }

    pub(in super::super) fn scan<S>(
        &mut self,
        candidate: &mut CompoundScalarMove<'_, S>,
        scan: &mut PrefixScan,
        mut stop: impl FnMut() -> bool,
    ) -> Option<bool> {
        let mut remaining = crate::phase::control::GENERATION_POLL_INTERVAL;
        let mut tick = || {
            remaining -= 1;
            if remaining == 0 {
                remaining = crate::phase::control::GENERATION_POLL_INTERVAL;
                if stop() {
                    return None;
                }
            }
            Some(())
        };
        let mut keep = |edits: &[CompoundScalarEdit<'_, S>]| {
            for edit in &edits[scan.processed..] {
                tick()?;
                let mut hasher = FastHasher::default();
                edit_key(edit).hash(&mut hasher);
                scan.fingerprint = scan.fingerprint.wrapping_add(hasher.finish());
                scan.processed += 1;
            }
            self.register_observed(
                scan.start,
                scan.fingerprint,
                edits,
                &mut scan.matched,
                &mut tick,
            )
        };
        if candidate.prefix_ends().is_some() {
            candidate.retain_prefixes(&mut scan.read, &mut scan.kept, keep)
        } else {
            keep(candidate.edits())
        }
    }

    #[cfg(test)]
    fn register<S>(
        &mut self,
        start: usize,
        fingerprint: u64,
        edits: &[CompoundScalarEdit<'_, S>],
        matched: &mut MatchedPrefix,
    ) -> bool {
        self.register_observed(start, fingerprint, edits, matched, &mut || Some(()))
            .unwrap()
    }

    fn register_observed<S>(
        &mut self,
        start: usize,
        fingerprint: u64,
        edits: &[CompoundScalarEdit<'_, S>],
        matched: &mut MatchedPrefix,
        tick: &mut impl FnMut() -> Option<()>,
    ) -> Option<bool> {
        let bucket = self.starts.entry((edits.len(), fingerprint)).or_default();
        for &offset in bucket.iter() {
            tick()?;
            let skip = if matched.offset == offset {
                matched.end
            } else {
                0
            };
            #[cfg(test)]
            {
                matched.compared += edits.len() - skip;
            }
            if same_edits(
                &self.arena[offset + skip..offset + edits.len()],
                &edits[skip..],
                tick,
            )? {
                matched.offset = offset;
                matched.end = edits.len();
                return Some(false);
            }
        }
        // Exact identities must outlive released moves. Only accepted endpoints
        // extend the arena, sharing the prefix already stored for this trial.
        let stored = self.arena.len() - start;
        for edit in &edits[stored..] {
            tick()?;
            self.arena.push(edit_key(edit));
        }
        bucket.push(start);
        Some(true)
    }
}

// Both slices come from the same length bucket. Compare borrowed keys so a
// reordered hit never needs a second copy of the recipe.
fn same_edits<S>(
    left: &[EditKey],
    right: &[CompoundScalarEdit<'_, S>],
    tick: &mut impl FnMut() -> Option<()>,
) -> Option<bool> {
    let mut equal = true;
    for (key, edit) in left.iter().zip(right) {
        tick()?;
        if *key != edit_key(edit) {
            equal = false;
            break;
        }
    }
    if equal {
        return Some(true);
    }
    if left.len() <= 8 {
        return Some(left.iter().all(|edit| {
            left.iter().filter(|value| *value == edit).count()
                == right
                    .iter()
                    .filter(|value| edit_key(value) == *edit)
                    .count()
        }));
    }
    let mut counts = FastMap::default();
    for edit in left {
        tick()?;
        *counts.entry(edit).or_insert(0_usize) += 1;
    }
    for edit in right {
        tick()?;
        let Some(count) = counts.get_mut(&edit_key(edit)) else {
            return Some(false);
        };
        if *count == 0 {
            return Some(false);
        }
        *count -= 1;
    }
    Some(true)
}

// Independent sorted oracle for the family traversal tests.
#[cfg(test)]
pub(in super::super) type AssignmentMoveKey = Vec<EditKey>;

#[cfg(test)]
pub(in super::super) fn normalized_move_key<S>(
    candidate: &CompoundScalarMove<'_, S>,
) -> AssignmentMoveKey {
    let mut keys: Vec<_> = candidate.edits().iter().map(edit_key).collect();
    keys.sort_unstable();
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edits(keys: &[EditKey]) -> Vec<CompoundScalarEdit<'static, ()>> {
        keys.iter()
            .map(|&(descriptor, entity, variable, value)| {
                CompoundScalarEdit::static_edit(
                    descriptor,
                    entity,
                    variable,
                    "value",
                    value,
                    |_, _, _| None,
                    |_, _, _, _| {},
                    None,
                )
            })
            .collect()
    }

    fn insert(index: &mut AssignmentMoveIndex, keys: &[EditKey]) -> bool {
        index.retain_unique(&mut CompoundScalarMove::new("ordinary", edits(keys)))
    }

    #[test]
    fn identity_matches_sorted_edit_multisets_including_long_permutations() {
        for len in [0, 1, 2, 8, 9, 31, 128] {
            let edits: Vec<_> = (0..len)
                .map(|row| {
                    (
                        row % 2,
                        row % 11,
                        row % 3,
                        (row % 4 != 0).then_some(row % 7),
                    )
                })
                .collect();
            for offset in 0..len.max(1) {
                let mut reordered = edits.clone();
                if len > 0 {
                    reordered.rotate_left(offset);
                    if offset % 2 == 0 {
                        reordered.reverse();
                    }
                }
                let mut seen = AssignmentMoveIndex::default();
                assert!(insert(&mut seen, &edits));
                assert!(!insert(&mut seen, &reordered));
                assert_eq!(seen.arena.len(), len);
            }
        }
    }

    #[test]
    fn identity_matches_sorted_reference_for_changed_and_reordered_recipes() {
        for seed in 0..512_usize {
            let len = seed % 65;
            let edits: Vec<_> = (0..len)
                .map(|row| (row % 3, row % 7, row % 2, Some((row + seed) % 5)))
                .collect();
            let mut changed = edits.clone();
            if len > 0 {
                changed.rotate_left(seed % len);
                changed.reverse();
                if seed % 3 == 0 {
                    changed[seed % len].3 = None;
                }
            }
            let mut seen = AssignmentMoveIndex::default();
            assert!(insert(&mut seen, &edits));
            let unique = insert(&mut seen, &changed);
            let mut expected = edits;
            expected.sort_unstable();
            changed.sort_unstable();
            assert_eq!(unique, expected != changed, "recipe {seed}");
        }
    }

    #[test]
    fn hash_collisions_never_collapse_distinct_edits_or_multiplicities() {
        let base = (0, 1, 0, Some(2));
        for len in [3, 8, 9, 32] {
            for changed in [
                (1, 1, 0, Some(2)),
                (0, 3, 0, Some(2)),
                (0, 1, 1, Some(2)),
                (0, 1, 0, None),
            ] {
                let mut seen = AssignmentMoveIndex::default();
                let mut colliding = |recipe: &[EditKey]| {
                    seen.register(
                        seen.arena.len(),
                        42,
                        &edits(recipe),
                        &mut MatchedPrefix::default(),
                    )
                };
                let mut recipe = vec![base; len];
                recipe[0] = changed;
                assert!(colliding(&recipe));
                recipe[1] = changed;
                assert!(colliding(&recipe));
                recipe.reverse();
                assert!(!colliding(&recipe));
                recipe[len - 1] = base;
                assert!(!colliding(&recipe));
                assert_eq!(&seen.starts[&(len, 42)][..], &[0, len]);
            }
        }
    }

    #[test]
    fn repeated_interval_compares_each_reordered_pair_once_and_checks_colliding_tail() {
        let keys: Vec<_> = (0..1024).map(|i| (0, i, 0, Some(i))).collect();
        let mut seen = AssignmentMoveIndex::default();
        let original = edits(&keys);
        let mut reordered = edits(&keys);
        for pair in reordered.chunks_exact_mut(2) {
            pair.swap(0, 1);
        }
        let mut first = MatchedPrefix::default();
        for end in (2..=keys.len()).step_by(2) {
            assert!(seen.register(0, 42, &original[..end], &mut first));
        }
        let start = seen.arena.len();
        let mut matched = MatchedPrefix::default();
        for end in (2..keys.len()).step_by(2) {
            assert!(!seen.register(start, 42, &reordered[..end], &mut matched));
        }
        reordered.last_mut().unwrap().to_value = None;
        assert!(seen.register(start, 42, &reordered, &mut matched));
        assert_eq!(matched.compared, keys.len());
    }

    #[test]
    fn interrupted_compaction_resumes_without_registering_the_same_endpoint_twice() {
        let keys: Vec<_> = (0..1024).map(|i| (0, i, 0, Some(i))).collect();
        let mut seen = AssignmentMoveIndex::default();
        assert!(insert(&mut seen, &keys[..1]));
        let mut trial = CompoundScalarMove::interval_trial(
            "interval",
            edits(&keys),
            (1..=keys.len()).collect(),
        );
        let original = trial.edits().as_ptr();
        let mut scan = seen.begin();
        let mut stops = 0;
        while seen.scan(&mut trial, &mut scan, || true).is_none() {
            stops += 1;
            assert!(stops < 12);
        }
        assert!(stops > 1);
        assert_eq!(trial.edits().as_ptr(), original);
        assert_eq!(trial.prefix_ends().unwrap(), (2..=1024).collect::<Vec<_>>());
        assert_eq!(&seen.arena[1..], keys);
        let mut duplicate = CompoundScalarMove::new("ordinary", edits(&keys));
        let mut scan = seen.begin();
        let mut polls = 0;
        assert_eq!(
            seen.scan(&mut duplicate, &mut scan, || {
                polls += 1;
                polls == 6
            }),
            None
        );
        assert_eq!(seen.scan(&mut duplicate, &mut scan, || false), Some(false));
    }

    #[test]
    fn interval_stores_one_tuple_per_edit_and_one_offset_per_end() {
        let keys: Vec<_> = (0..1024).map(|i| (0, i, 0, Some(i))).collect();
        let trial = || {
            CompoundScalarMove::interval_trial("interval", edits(&keys), (1..=keys.len()).collect())
        };
        let mut seen = AssignmentMoveIndex::default();
        assert!(seen.retain_unique(&mut trial()));
        assert_eq!(seen.arena, keys);
        assert_eq!(seen.starts.len(), keys.len());
        assert!(seen.starts.values().all(|starts| starts.as_slice() == [0]));
        seen.arena.shrink_to_fit();
        let capacity = seen.arena.capacity();
        assert!(!seen.retain_unique(&mut trial()));
        assert_eq!(seen.arena.capacity(), capacity);
        assert_eq!(seen.arena, keys);
        seen.clear();
        assert!(seen.starts.is_empty() && seen.arena.is_empty());
        assert!(seen.retain_unique(&mut trial()));
    }

    #[test]
    fn ordinary_and_interval_share_keys_and_trim_only_rejected_tail() {
        let keys: Vec<_> = (0..10).map(|i| (0, i, 0, None)).collect();
        let mut seen = AssignmentMoveIndex::default();
        for end in [2, 6, 10] {
            assert!(insert(&mut seen, &keys[..end]));
        }
        let start = seen.arena.len();
        let mut trial =
            CompoundScalarMove::interval_trial("interval", edits(&keys), vec![2, 4, 6, 8, 10]);
        assert!(seen.retain_unique(&mut trial));
        assert_eq!(trial.prefix_ends().unwrap(), &[4, 8]);
        assert_eq!(&seen.arena[start..], &keys[..8]);
        assert!(insert(&mut seen, &keys[..9]));
        for end in [4, 8, 9, 10] {
            assert!(!insert(&mut seen, &keys[..end]));
        }
        assert_eq!(seen.arena.len(), start + 8 + 9);
    }
}
