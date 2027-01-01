use super::*;

#[derive(Debug)]
struct StoredMove(Arc<AtomicUsize>);

impl Drop for StoredMove {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Move<TaskSolution> for StoredMove {
    type Undo = ();

    fn is_doable<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &D,
    ) -> bool {
        true
    }

    fn do_move<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &mut D,
    ) -> Self::Undo {
    }

    fn undo_move<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &mut D,
        _undo: Self::Undo,
    ) {
    }

    fn descriptor_index(&self) -> usize {
        0
    }

    fn entity_indices(&self) -> &[usize] {
        &[]
    }

    fn variable_name(&self) -> &str {
        "stored"
    }

    fn tabu_signature<D: solverforge_scoring::Director<TaskSolution>>(
        &self,
        _score_director: &D,
    ) -> Cow<'_, crate::heuristic::r#move::MoveTabuSignature> {
        let scope = crate::heuristic::r#move::metadata::MoveTabuScope::new(0, "stored");
        Cow::Owned(crate::heuristic::r#move::MoveTabuSignature::new(
            scope,
            &[1],
            &[1],
        ))
    }
}

#[test]
fn candidate_store_releases_payloads_without_reusing_stable_ids() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let first = store.push(StoredMove(Arc::clone(&drops)));
    let second = store.push(StoredMove(Arc::clone(&drops)));

    assert!(store.release_candidate(first));
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(store.candidate(first).is_none());
    assert!(!store.release_candidate(first));

    let third = store.push(StoredMove(Arc::clone(&drops)));
    assert_eq!(third.index(), 2);
    assert!(store.candidate(first).is_none());

    drop(store.take_candidate(third));
    assert!(store.release_candidate(second));
    assert_eq!(drops.load(Ordering::SeqCst), 3);
}

#[test]
fn streamed_ids_need_no_table_and_never_alias_later_overlaps() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let next = || StoredMove(Arc::clone(&drops));
    for i in 0..4096 {
        let id = store.push(next());
        assert_eq!(id.index(), i);
        assert!(store.release_candidate(id));
        assert!(store.candidate(id).is_none());
    }
    assert_eq!(store.take_position_pool().capacity(), 0);
    for _ in 0..3 {
        let first = store.push(next());
        let second = store.push(next());
        let third = store.push(next());
        assert!(store.release_candidate(first));
        assert!(store.get_mut(third).is_some());
        drop(store.take_candidate(second));
        assert!(store.release_candidate(third));
        let fresh = store.push(next());
        assert_eq!(fresh.index(), third.index() + 1);
        assert!(!store.release_candidate(first));
        assert!(store.candidate(third).is_none());
        assert!(store.release_candidate(fresh));
    }
    assert_eq!(drops.load(Ordering::SeqCst), store.len());
}

#[test]
fn a_retained_winner_does_not_index_every_rejected_trial() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let next = || StoredMove(Arc::clone(&drops));
    let mut winner = store.push(next());
    for i in 1..=4096 {
        let trial = store.push(next());
        assert_eq!(trial.index(), i);
        let rejected = if i % 997 == 0 {
            std::mem::replace(&mut winner, trial)
        } else {
            trial
        };
        assert!(store.release_candidate(rejected));
        assert!(store.candidate(rejected).is_none());
        assert!(store.candidate(winner).is_some());
    }
    let second = store.push(next());
    let third = store.push(next());
    assert!(store.release_candidate(winner));
    assert!(store.candidate(winner).is_none());
    assert!(store.candidate(CandidateId::new(4096)).is_none());
    assert!(store.get_mut(third).is_some());
    drop(store.take_candidate(second));
    drop(store.take_candidate(third));
    assert_eq!(drops.load(Ordering::SeqCst), store.len());
    assert!(store.take_position_pool().capacity() <= 4);
}

#[test]
fn multiple_retained_candidates_do_not_index_every_rejected_trial() {
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let mut held = Vec::new();
    for i in 0..4096 {
        let trial = store.push(StoredMove(Arc::new(AtomicUsize::new(i))));
        assert_eq!(trial.index(), i);
        if i < 17 {
            held.push(trial);
            continue;
        }
        let rejected = if i % 23 == 0 {
            std::mem::replace(&mut held[i % 17], trial)
        } else {
            trial
        };
        assert!(store.release_candidate(rejected));
        assert!(!store.release_candidate(rejected));
        for &id in &held {
            assert_eq!(
                store.get_mut(id).unwrap().0.load(Ordering::Relaxed),
                id.index()
            );
        }
    }
    for i in 0..store.len() {
        let id = CandidateId::new(i);
        assert_eq!(store.candidate(id).is_some(), held.contains(&id));
    }
    for id in held {
        assert_eq!(
            store.take_candidate(id).0.load(Ordering::Relaxed),
            id.index()
        );
    }
    assert!(store.take_position_pool().capacity() <= 128);
}

#[test]
fn compacted_ids_survive_regrowth_and_draining() {
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let mut live = Vec::new();
    for target in [7, 3, 32, 2, 64, 1, 21, 0, 12, 0] {
        for _ in 0..96 {
            let i = store.len();
            let id = store.push(StoredMove(Arc::new(AtomicUsize::new(i))));
            assert_eq!(id.index(), i);
            live.push(id);
            while live.len() > target {
                let removed = live.swap_remove((i * 13 + 7) % live.len());
                let payload = store.take_candidate(removed);
                assert_eq!(payload.0.load(Ordering::Relaxed), removed.index());
                assert!(!store.release_candidate(removed));
            }
        }
        for i in 0..store.len() {
            let id = CandidateId::new(i);
            assert_eq!(
                store.get_mut(id).map(|mov| mov.0.load(Ordering::Relaxed)),
                live.contains(&id).then_some(i)
            );
        }
    }
}

#[test]
fn candidate_store_tracks_displaced_ids_across_repeated_holes() {
    let mut store = CandidateStore::<TaskSolution, StoredMove>::new();
    let mut issued = Vec::new();
    for i in 0..128 {
        let payload = StoredMove(Arc::new(AtomicUsize::new(i)));
        let id = store.push(payload);
        assert_eq!(id.index(), i);
        issued.push((id, true));
        if i % 3 != 0 {
            let (removed, live) = &mut issued[i / 2];
            if i % 2 == 0 && *live {
                let taken = store.take_candidate(*removed);
                assert_eq!(taken.0.load(Ordering::Relaxed), removed.index());
            } else {
                assert_eq!(store.release_candidate(*removed), *live);
            }
            *live = false;
        }
        for &(key, live) in &issued {
            assert_eq!(store.candidate(key).is_some(), live);
            assert_eq!(
                store.get_mut(key).map(|m| m.0.load(Ordering::Relaxed)),
                live.then_some(key.index())
            );
        }
    }
}
