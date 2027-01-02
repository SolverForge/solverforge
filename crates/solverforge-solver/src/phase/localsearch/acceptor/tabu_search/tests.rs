use std::collections::VecDeque;

use solverforge_core::score::SoftScore;

use super::*;
use crate::heuristic::r#move::metadata::MoveTabuScope;

const SCOPE: MoveTabuScope = MoveTabuScope::new(0, "worker");

#[derive(Clone, Debug)]
struct Plan;

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        None
    }

    fn set_score(&mut self, _score: Option<Self::Score>) {}
}

fn acceptor(move_tenure: Option<usize>, undo_tenure: Option<usize>) -> TabuSearchAcceptor<Plan> {
    let mut acceptor = TabuSearchAcceptor::new(TabuSearchPolicy {
        entity_tabu_size: None,
        value_tabu_size: None,
        move_tabu_size: move_tenure,
        undo_move_tabu_size: undo_tenure,
        aspiration_enabled: true,
    });
    acceptor.phase_started(&SoftScore::of(0));
    acceptor
}

/// An identity too long for inline storage, so its address proves ownership.
fn heap_identity(id: u64) -> MoveIdentity {
    let identity: MoveIdentity = (0..12).map(|part| id * 100 + part).collect();
    assert!(identity.spilled());
    identity
}

fn stored_addresses(memory: &IdentityMemory) -> Vec<*const u64> {
    memory
        .entries
        .iter()
        .flatten()
        .map(|identity| identity.as_ptr())
        .collect()
}

#[test]
fn self_undoing_identity_is_moved_into_exactly_one_memory() {
    for (move_tenure, undo_tenure) in [
        (Some(2), Some(2)),
        (Some(3), Some(1)),
        (Some(1), Some(3)),
        (Some(2), None),
        (None, Some(2)),
    ] {
        let mut acceptor = acceptor(move_tenure, undo_tenure);
        let identity = heap_identity(1);
        let address = identity.as_ptr();
        let signature = MoveTabuSignature::from_self_undoing_identity(SCOPE, identity);

        acceptor.step_ended(&SoftScore::of(0), Some(signature));

        let mut stored = stored_addresses(&acceptor.move_memory);
        stored.extend(stored_addresses(&acceptor.reverse_move_memory));
        assert_eq!(stored, [address], "{move_tenure:?}/{undo_tenure:?}");
    }
}

#[test]
fn explicit_identities_are_moved_into_their_own_memories() {
    let mut acceptor = acceptor(Some(2), Some(2));
    let (forward, reverse) = (heap_identity(1), heap_identity(2));
    let (forward_address, reverse_address) = (forward.as_ptr(), reverse.as_ptr());

    acceptor.step_ended(
        &SoftScore::of(0),
        Some(MoveTabuSignature::from_identity(SCOPE, forward, reverse)),
    );

    assert_eq!(stored_addresses(&acceptor.move_memory), [forward_address]);
    assert_eq!(
        stored_addresses(&acceptor.reverse_move_memory),
        [reverse_address]
    );
}

fn remember(memory: &mut VecDeque<u64>, tenure: Option<usize>, id: u64) {
    if let Some(tenure) = tenure {
        memory.push_back(id);
        if memory.len() > tenure {
            memory.pop_front();
        }
    }
}

#[test]
fn verdicts_match_two_independent_memories_for_every_tenure_pair() {
    // Equal ids are self-undoing. The sequence mixes both kinds, repeats
    // identities and includes steps without an accepted move.
    let steps = [
        Some((1, 1)),
        Some((2, 3)),
        Some((4, 4)),
        None,
        Some((3, 2)),
        Some((1, 1)),
        Some((5, 5)),
        Some((6, 1)),
        None,
        Some((4, 4)),
        Some((7, 8)),
        Some((2, 2)),
        Some((8, 7)),
    ];
    let tenures = [None, Some(1), Some(2), Some(3), Some(5)];
    let current = SoftScore::of(0);

    for move_tenure in tenures {
        for undo_tenure in tenures {
            if move_tenure.is_none() && undo_tenure.is_none() {
                continue;
            }
            let mut acceptor = acceptor(move_tenure, undo_tenure);
            let (mut exact, mut reverse) = (VecDeque::new(), VecDeque::new());

            for (step, accepted) in steps.into_iter().enumerate() {
                let signature = accepted.map(|(id, undo)| {
                    remember(&mut exact, move_tenure, id);
                    remember(&mut reverse, undo_tenure, undo);
                    if id == undo {
                        MoveTabuSignature::new_self_undoing(SCOPE, &[id])
                    } else {
                        MoveTabuSignature::new(SCOPE, &[id], &[undo])
                    }
                });
                acceptor.step_ended(&current, signature);

                for id in 0..10 {
                    let candidate = MoveTabuSignature::new(SCOPE, &[id], &[99]);
                    let tabu = exact.contains(&id) || reverse.contains(&id);
                    assert_eq!(
                        acceptor.is_accepted(&current, &current, Some(&candidate)),
                        !tabu,
                        "tenures {move_tenure:?}/{undo_tenure:?}, step {step}, id {id}"
                    );
                    assert!(
                        acceptor.is_accepted(&current, &SoftScore::of(1), Some(&candidate)),
                        "a new best score overrides every tabu identity"
                    );
                }

                // A slot owned by the other memory must not match an empty id.
                let empty = MoveTabuSignature::new(SCOPE, &[], &[99]);
                assert!(acceptor.is_accepted(&current, &current, Some(&empty)));
            }
        }
    }
}
