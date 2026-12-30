use super::*;

#[test]
fn sustained_escape_resets_on_incumbent() {
    use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
    let mut h = History::new(vec![vec![0, 0]], 1);
    h.ledger.protect_effects = true;
    let score = SoftScore::of(0);
    for id in 0..=256 {
        h.begin_step(score);
        assert_eq!(h.ledger.extended_escape, id == 256);
        let policy =
            h.ledger.policies[0].get_or_insert_with(|| Productivity::new(vec![1, 1], 0, 1));
        let lane = policy.reserve().unwrap();
        h.ledger.attempt(0, lane, true, false);
        h.ledger.consume(0, Trial::Retain(id));
        let next = SoftScore::of(i64::from(id == 256));
        h.committed(id, score, score, next, Some(next));
        h.finish_step();
    }
    let plateau: u64 = h.ledger.report.nodes[0]
        .iter()
        .map(|counts| counts.plateau_commits)
        .sum();
    // Two 16-commit dry windows precede plateau entry. Include the winner
    // that returns to the progress context on the next step.
    assert_eq!(plateau, 257 - 32);
    h.begin_step(SoftScore::of(1));
    assert!(!h.ledger.extended_escape);
}
