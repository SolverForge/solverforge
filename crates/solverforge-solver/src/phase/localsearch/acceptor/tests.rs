use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{BendableScore, HardSoftScore, SoftScore};
use std::any::Any;

use super::*;
use crate::heuristic::r#move::{metadata::MoveTabuScope, MoveTabuSignature};

#[derive(Clone, Debug)]
struct DummySolution {
    score: Option<SoftScore>,
}

impl PlanningSolution for DummySolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[derive(Clone, Debug)]
struct BendableSolution {
    score: Option<BendableScore<1, 2>>,
}

impl PlanningSolution for BendableSolution {
    type Score = BendableScore<1, 2>;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

#[derive(Clone, Debug)]
struct HardSoftSolution {
    score: Option<HardSoftScore>,
}

impl PlanningSolution for HardSoftSolution {
    type Score = HardSoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn signature(
    descriptor_index: usize,
    variable_name: &'static str,
    entity_ids: &[u64],
    destination_value_ids: &[u64],
    move_id: &[u64],
    undo_move_id: &[u64],
) -> MoveTabuSignature {
    let scope = MoveTabuScope::new(descriptor_index, variable_name);
    MoveTabuSignature::new(scope, move_id, undo_move_id)
        .with_entity_tokens(
            entity_ids
                .iter()
                .copied()
                .map(|entity_id| scope.entity_token(entity_id)),
        )
        .with_destination_value_tokens(
            destination_value_ids
                .iter()
                .copied()
                .map(|value_id| scope.value_token(value_id)),
        )
}

fn policy(
    entity_tabu_size: Option<usize>,
    value_tabu_size: Option<usize>,
    move_tabu_size: Option<usize>,
    undo_move_tabu_size: Option<usize>,
    aspiration_enabled: bool,
) -> TabuSearchPolicy {
    TabuSearchPolicy {
        entity_tabu_size,
        value_tabu_size,
        move_tabu_size,
        undo_move_tabu_size,
        aspiration_enabled,
    }
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => match payload.downcast::<&'static str>() {
            Ok(message) => (*message).to_string(),
            Err(_) => "<non-string panic>".to_string(),
        },
    }
}

#[test]
fn hill_climbing_accepts_only_improving_moves() {
    let mut acceptor = HillClimbingAcceptor::new();

    assert!(
        <HillClimbingAcceptor as Acceptor<DummySolution>>::is_accepted(
            &mut acceptor,
            &SoftScore::of(-10),
            &SoftScore::of(-5),
            None,
        )
    );
    assert!(
        !<HillClimbingAcceptor as Acceptor<DummySolution>>::is_accepted(
            &mut acceptor,
            &SoftScore::of(-5),
            &SoftScore::of(-10),
            None,
        )
    );
    assert!(
        !<HillClimbingAcceptor as Acceptor<DummySolution>>::is_accepted(
            &mut acceptor,
            &SoftScore::of(-5),
            &SoftScore::of(-5),
            None,
        )
    );
}

#[test]
fn late_acceptance_uses_late_score_threshold() {
    let mut acceptor = LateAcceptanceAcceptor::<DummySolution>::new(5);
    acceptor.phase_started(&SoftScore::of(-10));

    assert!(acceptor.is_accepted(&SoftScore::of(-10), &SoftScore::of(-5), None));
    assert!(acceptor.is_accepted(&SoftScore::of(-10), &SoftScore::of(-10), None));
    assert!(!acceptor.is_accepted(&SoftScore::of(-10), &SoftScore::of(-15), None));
}

#[test]
fn late_acceptance_keeps_history_after_lowest_level_improvement() {
    let mut acceptor = LateAcceptanceAcceptor::<DummySolution>::new(5);
    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-8), None);

    // The late entry is still the initial -10, so a move worse than the new
    // best -8 but better than -10 is accepted. Re-anchoring on the best would
    // reject it and leave nothing but hill climbing.
    assert!(acceptor.is_accepted(&SoftScore::of(-8), &SoftScore::of(-9), None));
    assert!(!acceptor.is_accepted(&SoftScore::of(-8), &SoftScore::of(-11), None));
}

#[test]
fn late_acceptance_keeps_history_after_soft_only_improvement() {
    let mut acceptor = LateAcceptanceAcceptor::<HardSoftSolution>::new(5);
    acceptor.phase_started(&HardSoftScore::of(0, -10));
    acceptor.step_ended(&HardSoftScore::of(0, -8), None);

    assert!(acceptor.is_accepted(&HardSoftScore::of(0, -8), &HardSoftScore::of(0, -9), None));
}

#[test]
fn late_acceptance_re_anchors_when_a_dominating_level_changes() {
    let mut acceptor = LateAcceptanceAcceptor::<HardSoftSolution>::new(5);
    acceptor.phase_started(&HardSoftScore::of(-1, -10));
    acceptor.step_ended(&HardSoftScore::of(0, -20), None);

    // Every late entry is now the feasible best: a move that keeps the hard
    // level but worsens the soft level below it is no longer admitted by a
    // stale infeasible entry.
    assert!(!acceptor.is_accepted(&HardSoftScore::of(0, -20), &HardSoftScore::of(0, -25), None));
    assert!(acceptor.is_accepted(&HardSoftScore::of(0, -20), &HardSoftScore::of(0, -20), None));
}

#[test]
fn late_acceptance_keeps_history_after_bendable_soft_improvement() {
    let mut acceptor = LateAcceptanceAcceptor::<BendableSolution>::new(5);
    acceptor.phase_started(&BendableScore::of([0], [-10, -10]));
    // The first soft level improves: a soft level, so the history stays.
    acceptor.step_ended(&BendableScore::of([0], [-8, -10]), None);

    assert!(acceptor.is_accepted(
        &BendableScore::of([0], [-8, -10]),
        &BendableScore::of([0], [-9, -10]),
        None
    ));
}

/// After a whole window of steps at one score, an equal move is refused and
/// the least worse soft move is taken instead, never a hard-worse one.
#[test]
fn late_acceptance_leaves_a_flat_window_by_a_worse_soft_move() {
    let mut acceptor = LateAcceptanceAcceptor::<HardSoftSolution>::new(3);
    let flat = HardSoftScore::of(0, -10);
    acceptor.phase_started(&flat);
    for _ in 0..2 {
        acceptor.step_ended(&flat, None);
        assert!(acceptor.is_accepted(&flat, &flat, None));
    }
    acceptor.step_ended(&flat, None);

    assert!(!acceptor.is_accepted(&flat, &flat, None));
    assert!(acceptor.is_accepted(&flat, &HardSoftScore::of(0, -12), None));
    assert!(acceptor.is_accepted(&flat, &HardSoftScore::of(0, -9), None));
    assert!(!acceptor.is_accepted(&flat, &HardSoftScore::of(-1, 0), None));

    acceptor.step_ended(&HardSoftScore::of(0, -12), None);
    assert!(acceptor.is_accepted(&HardSoftScore::of(0, -12), &HardSoftScore::of(0, -12), None));
}

#[test]
fn late_acceptance_re_anchors_when_a_bendable_hard_level_changes() {
    let mut acceptor = LateAcceptanceAcceptor::<BendableSolution>::new(5);
    acceptor.phase_started(&BendableScore::of([-1], [-10, -10]));
    acceptor.step_ended(&BendableScore::of([0], [-20, -20]), None);

    assert!(!acceptor.is_accepted(
        &BendableScore::of([0], [-20, -20]),
        &BendableScore::of([0], [-25, -20]),
        None
    ));
}

#[test]
fn tabu_search_blocks_recent_entities_and_allows_aspiration() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(Some(3), None, None, None, true));
    let first = signature(0, "worker", &[7], &[], &[10], &[11]);
    let second = signature(0, "worker", &[7], &[], &[12], &[13]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(first.clone()));

    assert!(!acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-9), Some(&second),));

    assert!(acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-5), Some(&second),));
}

#[test]
fn tabu_search_blocks_recent_values() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(None, Some(2), None, None, false));
    let first = signature(0, "worker", &[], &[42], &[10], &[11]);
    let second = signature(0, "worker", &[], &[42], &[12], &[13]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(first.clone()));

    assert!(!acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-8), Some(&second),));
}

#[test]
fn tabu_search_blocks_exact_move_and_undo_move() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(None, None, Some(2), Some(2), false));
    let committed = signature(0, "worker", &[], &[], &[10, 20], &[30, 40]);
    let exact_repeat = signature(0, "worker", &[], &[], &[10, 20], &[99]);
    let undo_repeat = signature(0, "worker", &[], &[], &[30, 40], &[10, 20]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(committed.clone()));

    assert!(!acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-8), Some(&exact_repeat),));
    assert!(!acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-8), Some(&undo_repeat),));
}

#[test]
fn tabu_search_self_undoing_move_blocks_both_memories() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(None, None, None, Some(2), false));
    let committed = MoveTabuSignature::new_self_undoing(MoveTabuScope::new(0, "worker"), &[10, 20]);
    let same_id_repeat = signature(0, "worker", &[], &[], &[10, 20], &[10, 20]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(committed.clone()));

    // The reverse memory must hold the real move identity, not an emptied
    // vector: a self-undoing move is tabu under an undo-only policy.
    assert!(!acceptor.is_accepted(
        &SoftScore::of(-9),
        &SoftScore::of(-8),
        Some(&same_id_repeat)
    ));
}

#[test]
fn tabu_search_undo_memory_matches_candidate_move_identity() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(None, None, None, Some(2), false));
    let committed = signature(0, "worker", &[], &[], &[10], &[20]);
    let reverse = signature(0, "worker", &[], &[], &[20], &[10]);
    let unrelated_with_same_undo_id = signature(0, "worker", &[], &[], &[30], &[20]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(committed.clone()));

    assert!(!acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-8), Some(&reverse)));
    assert!(acceptor.is_accepted(
        &SoftScore::of(-9),
        &SoftScore::of(-8),
        Some(&unrelated_with_same_undo_id)
    ));
}

#[test]
fn tabu_search_requires_signatures() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(Some(1), None, None, None, true));
    acceptor.phase_started(&SoftScore::of(-10));

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        acceptor.is_accepted(&SoftScore::of(-10), &SoftScore::of(-9), None)
    }));

    assert!(result.is_err());
    assert!(acceptor.requires_move_signatures());
}

#[test]
fn tabu_search_clears_memories_on_phase_end() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(Some(1), Some(1), Some(1), Some(1), false));
    let sig = signature(0, "worker", &[1], &[2], &[3], &[4]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(sig.clone()));
    assert!(!acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-8), Some(&sig)));

    acceptor.phase_ended();
    acceptor.phase_started(&SoftScore::of(-10));

    assert!(acceptor.is_accepted(&SoftScore::of(-10), &SoftScore::of(-9), Some(&sig)));
}

#[test]
fn tabu_search_move_only_policy_blocks_recent_exact_move() {
    let mut acceptor = TabuSearchAcceptor::<DummySolution>::new(TabuSearchPolicy::move_only(10));
    let committed = signature(0, "worker", &[], &[], &[10, 20], &[30, 40]);
    let repeated = signature(0, "worker", &[], &[], &[10, 20], &[99]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(committed.clone()));

    assert!(!acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-9), Some(&repeated)));
}

#[test]
fn tabu_search_rejects_zero_tenures_at_acceptor_boundary() {
    for (field_name, policy) in [
        ("entity_tabu_size", policy(Some(0), None, None, None, true)),
        ("value_tabu_size", policy(None, Some(0), None, None, true)),
        ("move_tabu_size", policy(None, None, Some(0), None, true)),
        (
            "undo_move_tabu_size",
            policy(None, None, None, Some(0), true),
        ),
    ] {
        let result = std::panic::catch_unwind(|| {
            let _ = TabuSearchAcceptor::<DummySolution>::new(policy);
        });
        let message = panic_message(result.expect_err("zero tabu size must panic"));
        assert_eq!(
            message,
            format!("tabu_search field `{field_name}` must be greater than 0")
        );
    }
}

#[test]
fn tabu_search_scoped_tokens_do_not_collide_across_variables() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(Some(2), Some(2), None, None, false));
    let first = signature(0, "worker_a", &[7], &[42], &[10], &[11]);
    let second = signature(0, "worker_b", &[7], &[42], &[12], &[13]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(first.clone()));

    assert!(acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-8), Some(&second)));
}

#[test]
fn tabu_search_reverse_memory_survives_tenure_eviction_transfer() {
    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(None, None, Some(1), Some(1), false));
    let first = signature(0, "worker", &[], &[], &[10], &[20]);
    let reverse_of_first = signature(0, "worker", &[], &[], &[20], &[10]);
    let unrelated = signature(0, "worker", &[], &[], &[30], &[40]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(unrelated.clone()));
    acceptor.step_ended(&SoftScore::of(-9), Some(first.clone()));

    // Tenure 1: the unrelated identity was evicted; the reverse of `first`
    // must still be blocked by the surviving owned token.
    assert!(!acceptor.is_accepted(
        &SoftScore::of(-9),
        &SoftScore::of(-8),
        Some(&reverse_of_first)
    ));
    let reverse_of_evicted = signature(0, "worker", &[], &[], &[40], &[30]);
    assert!(acceptor.is_accepted(
        &SoftScore::of(-9),
        &SoftScore::of(-8),
        Some(&reverse_of_evicted)
    ));
}

#[test]
fn tabu_search_signature_tokens_keep_duplicate_entity_ids_distinct() {
    use crate::heuristic::r#move::metadata::ScopedEntityTabuToken;

    let mut acceptor =
        TabuSearchAcceptor::<DummySolution>::new(policy(Some(2), None, None, None, true));
    let scope = MoveTabuScope::new(0, "worker");
    let duplicate = MoveTabuSignature::new(scope, &[10], &[11])
        .with_entity_tokens([scope.entity_token(7), scope.entity_token(7)]);
    let other_scope_duplicate = ScopedEntityTabuToken {
        scope: MoveTabuScope::new(0, "other"),
        entity_id: 7,
    };
    let single =
        MoveTabuSignature::new(scope, &[12], &[13]).with_entity_tokens([other_scope_duplicate]);

    acceptor.phase_started(&SoftScore::of(-10));
    acceptor.step_ended(&SoftScore::of(-9), Some(duplicate));

    assert!(
        acceptor.is_accepted(&SoftScore::of(-9), &SoftScore::of(-8), Some(&single)),
        "same entity id in another scope must not collide with a repeated token"
    );
}
