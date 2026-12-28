use super::*;
use crate::stats::choice::{Trial, FREEZE_SHARES};

fn turns(r: &crate::stats::choice::WorkReport) -> Vec<(usize, usize, u64, bool, Trial)> {
    r.consumed.iter().filter(|t| t.0 == 2).copied().collect()
}

fn change_pair(steps: u64) -> SolverConfig {
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    cfg.search_policy = Some(SearchPolicy::Adaptive);
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    let Some(MoveSelectorConfig::UnionMoveSelector(u)) = &mut phase.move_selector else {
        unreachable!()
    };
    u.selectors[1] = MoveSelectorConfig::ChangeMoveSelector(solverforge_config::ChangeMoveConfig {
        selection_order: Some(SelectionOrder::Original),
        ..Default::default()
    });
    u.weights = vec![2, 1];
    u.weighting = Some(solverforge_config::UnionWeighting::Fixed);
    phase.termination.as_mut().unwrap().step_count_limit = Some(steps);
    cfg
}

#[test]
fn learned_turn_reaches_commit() {
    let cfg = change_pair(14);
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let mut cfg = cfg.clone();
        cfg.move_thread_count = threads;
        let before = run_observed(cfg.clone()).1;
        FREEZE_SHARES.set(true);
        let frozen_before = run_observed(cfg.clone()).1;
        FREEZE_SHARES.set(false);
        assert_eq!(before, frozen_before);
        let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
            unreachable!()
        };
        phase.termination.as_mut().unwrap().step_count_limit = Some(15);
        FREEZE_SHARES.set(true);
        let (blind, frozen) = run_observed(cfg.clone());
        FREEZE_SHARES.set(false);
        let (report, after) = run_observed(cfg);
        assert_eq!(blind.updates.first(), report.updates.first());
        assert!(blind.redirects.is_empty());
        let differences: Vec<_> = before
            .iter()
            .zip(&frozen)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(differences, [0]);
        assert_eq!(blind.commits, report.commits);
        assert_eq!(blind.nodes[2][1].committed, 1);
        assert_eq!(report.nodes[2][1].committed, 0);
        let redirect = report.redirects[&(2, 0)];
        assert_eq!(redirect.previous_lane, 1);
        let live = turns(&report);
        let control = turns(&blind);
        let at = redirect.attempt as usize - 1;
        assert_eq!(&live[..at], &control[..at]);
        // The first changed pull is not a scored win. Both attempts are
        // unusable. Follow the actual first-accepted winners to the edit.
        assert_eq!(live[at], (2, 0, 1, true, Trial::NotDoable));
        assert_eq!(control[at], (2, 1, 1, true, Trial::NotDoable));
        assert!(matches!(
            live.last(),
            Some((2, 0, 1, true, Trial::Retain(_)))
        ));
        assert!(matches!(
            control.last(),
            Some((2, 1, 1, true, Trial::Retain(_)))
        ));
        assert_eq!(blind.shares[2], [Some((2, 3)), Some((1, 3))]);
        let changed: Vec<_> = before
            .iter()
            .zip(&after)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .collect();
        assert_eq!(changed, vec![(46, (&Some(1), &Some(2)))]);
        let winners: Vec<_> = report
            .consumed
            .iter()
            .filter(|e| e.0 == 2 && matches!(e.4, Trial::Retain(_)))
            .map(|e| e.1)
            .collect();
        // With feedback disconnected the same update is recorded, but the
        // ordered branch wins step 15 and changes row zero instead.
        assert_eq!(report.updates.first(), Some(&(2, vec![3, 1])));
        assert_eq!(winners, [0; 15]);
        assert_eq!(winners.len() as u64, report.commits);
    }
}

#[test]
fn first_redirect_retains_the_winning_edit() {
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        let run = |steps, frozen| {
            let mut cfg = change_pair(steps);
            cfg.random_seed = Some(0);
            cfg.move_thread_count = threads.clone();
            FREEZE_SHARES.set(frozen);
            let result = run_observed(cfg);
            FREEZE_SHARES.set(false);
            result
        };
        let (prefix, before) = run(7, false);
        assert_eq!(before, run(7, true).1);
        let (live, after) = run(8, false);
        let (blind, _) = run(8, true);
        let redirect = live.redirects[&(2, 0)];
        assert_eq!(
            (
                redirect.updated_after,
                redirect.attempt,
                redirect.previous_lane
            ),
            (18, 23, 1)
        );
        assert_eq!((redirect.before, redirect.after), ((2, 3), (3, 4)));
        let actual = turns(&live);
        let frozen = turns(&blind);
        assert_eq!(&actual[..22], &frozen[..22]);
        assert_eq!(frozen[22].1, 1);
        assert_eq!(actual.len(), 23);
        // FirstAccepted ends the step here. Ledger::commit checks this exact retained ID.
        assert_eq!(actual[22], (2, 0, 1, true, Trial::Retain(1)));
        assert_eq!(live.commits, 8);
        assert_eq!(live.nodes[2][0].committed, prefix.nodes[2][0].committed + 1);
        let changed: Vec<_> = before
            .iter()
            .zip(&after)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .collect();
        assert_eq!(changed, vec![(47, (&Some(0), &Some(1)))]);
    }
}
