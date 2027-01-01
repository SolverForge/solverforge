use super::*;

pub(super) fn traversals(binding: &ScalarAssignmentBinding<Plan>, plan: &Plan) -> [Ledger; 3] {
    let warmed = |learn| {
        let (_, mut work) = first_edits(binding, plan, true, learn);
        let policy = work.policies[1].as_ref().unwrap();
        assert_eq!(policy.shares().min() != policy.shares().max(), learn);
        // Keep the traversal debt, but count only the upcoming drain.
        work.report.nodes[0].fill_with(Default::default);
        work.report.consumed.clear();
        work
    };
    [
        Ledger::new(vec![vec![FAMILY_COUNT]], 1),
        warmed(false),
        warmed(true),
    ]
}

#[test]
fn sole_group_switches_first_yield_against_ring_and_fixed_smooth() {
    use AssignmentMoveFamily::{OptionalRelease, Reassignment};
    let (binding, mut plan) = fixture_with("switch", |s| s.with_required_entity(|_, _| false));
    plan.values = vec![Some(0)];
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    // Drain every step so both choices stay available and the next opening
    // starts with no residual debt. Only the rewarded edit changes.
    let run = |smooth, learn| {
        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        work.learn_family = smooth;
        work.protect_effects = smooth;
        let mut first = Vec::new();
        for reward_release in [true, false] {
            for _ in 0..32 {
                work.start_step();
                let mut cursor = ScalarAssignmentMoveCursor::new(&binding, &plan, options);
                let mut retained = false;
                let mut seen = [false; 2];
                loop {
                    let candidate = cursor.pull_family(&binding, &plan, &mut || false, &mut work);
                    work.attempt(0, 0, candidate.is_some(), false);
                    let Some(m) = candidate else {
                        work.consume(0, Trial::Unscored);
                        break;
                    };
                    let release = m.edits()[0].to_value.is_none();
                    if seen == [false; 2] {
                        first.push(release);
                    }
                    seen[usize::from(release)] = true;
                    let trial = if !retained && release == reward_release {
                        retained = true;
                        Trial::Retain(0)
                    } else {
                        Trial::Reject
                    };
                    work.trial(0, 1, true);
                    work.consume(0, trial);
                }
                assert_eq!(seen, [true; 2]);
                work.commit(0, None, |_, _, row| row.direct_gain += 4);
                if learn {
                    work.policies[1].as_mut().unwrap().finish();
                }
            }
        }
        let lanes = &work.report.nodes[0][1..];
        assert!(lanes.iter().all(|lane| lane.failed == 64));
        for family in [OptionalRelease, Reassignment] {
            assert_eq!(lanes[family as usize].committed, 32);
        }
        first
    };
    let ring = run(false, false);
    let fixed = run(true, false);
    let learned = run(true, true);
    assert_eq!(ring, [false; 64]);
    assert_eq!(fixed, ring);
    assert_eq!(learned[0], fixed[0]);
    assert!(learned[31] && learned[32]);
    assert!(!learned[63]);
}
