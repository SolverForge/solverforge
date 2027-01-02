use super::*;
use crate::stats::choice::{Trial, FREEZE_SHARES};

#[path = "link/published.rs"]
mod published;
#[path = "link/recovery.rs"]
mod recovery;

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
        // Six steps: both lanes load six rows (five probes each). Lane 0
        // pays two pulls plus endpoint, score and undo; lane 1 pays one pull.
        // Work 60:36 and all gains on lane 0 give Q16 rates 87381:37449.
        // Applying base weights 2:1 reduces 174762:37449 to 14:3.
        assert_eq!(report.updates.first(), Some(&(2, vec![14, 3])));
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
        let (prefix, before) = run(6, false);
        assert_eq!(before, run(6, true).1);
        let (live, after) = run(7, false);
        let (blind, frozen_after) = run(7, true);
        let redirect = live.redirects[&(2, 0)];
        // After six complete 2:1 cycles the debts are zero. With 14:3,
        // lane 0 takes both pulls of step seven instead of yielding the
        // second to lane 1. The frozen run needs a third pull to catch up.
        assert_eq!(
            (
                redirect.updated_after,
                redirect.attempt,
                redirect.previous_lane
            ),
            (18, 20, 1)
        );
        assert_eq!((redirect.before, redirect.after), ((2, 3), (14, 17)));
        let actual = turns(&live);
        let frozen = turns(&blind);
        assert_eq!(&actual[..19], &frozen[..19]);
        assert_eq!(frozen[19], (2, 1, 1, true, Trial::NotDoable));
        assert_eq!(frozen[20], (2, 0, 1, true, Trial::Retain(2)));
        assert_eq!(after, frozen_after);
        assert_eq!(actual.len(), 20);
        // FirstAccepted ends the step here. Ledger::commit checks this exact retained ID.
        assert_eq!(actual[19], (2, 0, 1, true, Trial::Retain(1)));
        assert_eq!(live.commits, 7);
        assert_eq!(live.nodes[2][0].committed, prefix.nodes[2][0].committed + 1);
        let changed: Vec<_> = before
            .iter()
            .zip(&after)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .collect();
        assert_eq!(changed, vec![(14, (&Some(0), &Some(1)))]);

        // The earlier redirect does not displace the next seeded edit.
        let (next, mut workers) = run(8, false);
        assert_eq!(next.commits, 8);
        assert_eq!(next.nodes[2][0].committed, live.nodes[2][0].committed + 1);
        assert_eq!(workers[47].replace(0), Some(1));
        assert_eq!(workers, after);
    }
}

// A single edit can close the only opening for a better joint repair.
// FirstAccepted must still stop. BestScore must still compare both, even
// when the second provider has returned nothing for an entire window.
#[test]
fn a_cheap_gain_cannot_hide_a_better_repair_from_best_score() {
    fn cheap(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
        let worker = ScalarTarget::from_descriptor_index(0, "worker");
        let Some(row) = plan.workers.iter().position(|&w| w == Some(0)) else {
            return vec![];
        };
        if row > 16 {
            return vec![];
        }
        let target = if row == 16 { 2 } else { 1 };
        vec![RepairCandidate::new(
            "advance",
            vec![worker.set(row, Some(target))],
        )]
    }
    fn joint(plan: &Shifts, _: RepairLimits) -> Vec<RepairCandidate<Shifts>> {
        if plan.workers[15] != Some(1) || plan.workers[16] != Some(0) {
            return vec![];
        }
        let worker = ScalarTarget::from_descriptor_index(0, "worker");
        vec![RepairCandidate::new(
            "pair",
            vec![worker.set(16, Some(2)), worker.set(17, Some(2))],
        )]
    }
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        for first in [true, false] {
            let mut cfg = change_pair(17);
            cfg.move_thread_count = threads.clone();
            let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
                unreachable!()
            };
            if !first {
                phase.forager = Some(ForagerConfig::BestScore {});
            }
            let Some(MoveSelectorConfig::UnionMoveSelector(u)) = &mut phase.move_selector else {
                unreachable!()
            };
            u.selectors = vec![branch("cheap"), branch("joint")];
            u.weights = vec![20, 1];
            let mut runner = CompiledRuntimeRunner::compile(
                &mut cfg,
                with_repairs(vec![
                    ConflictRepair::new("cheap", cheap),
                    ConflictRepair::new("joint", joint),
                ]),
            )
            .unwrap();
            let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 42])).with_seed(7);
            enable_work_trace(&mut scope);
            scope.start_solving();
            runner.solve(&mut scope);
            let stats = scope.stats().snapshot();
            let trace = stats.candidate_trace.unwrap();
            let report = &trace.choices[0];
            let root = &report.nodes[2];
            assert_eq!(report.commits, 17);
            assert!(!report.updates.is_empty());
            assert_eq!(root[0].accepted, 17);
            let joint_wins = u64::from(!first);
            assert_eq!(root[0].committed, 17 - joint_wins);
            assert_eq!(root[0].direct_gain, 4 * u128::from(17 - joint_wins));
            assert_eq!(root[1].committed, joint_wins);
            assert_eq!(root[1].direct_gain, 4 * u128::from(joint_wins));
            assert_eq!(
                scope.best_score(),
                Some(&HardSoftScore::of(if first { -420 } else { -397 }, 0))
            );
            assert_eq!(
                scope.best_solution().unwrap().workers[17],
                Some(if first { 0 } else { 2 })
            );
            // Every opened provider is charged once, even an empty one.
            // Pulling the end marker after a stored result does not reopen it.
            assert_eq!(root[0].work.opens, 17);
            assert_eq!(root[0].work.probes, 17);
            assert_eq!(root[1].work.opens, if first { 1 } else { 17 });
            assert_eq!(root[1].work.probes, u128::from(joint_wins));
        }
    }
}
