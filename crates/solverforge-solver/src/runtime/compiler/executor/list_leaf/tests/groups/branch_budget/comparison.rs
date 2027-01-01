//! Compare the same three displaced stops with regional regret plus descent.
use super::super::super::super::RuntimeListMove;
use super::*;

// Inserting the three removed stops in fixed order enumerates every final
// layout once, including repairs that put several stops on one owner.
fn best_cost(rows: &mut [Vec<usize>], pending: &[usize], cost: &impl Fn(&[usize]) -> i64) -> i64 {
    let Some((&stop, rest)) = pending.split_first() else {
        return rows.iter().map(|row| cost(row)).sum();
    };
    let mut best = i64::MAX;
    for owner in 0..rows.len() {
        for gap in 0..=rows[owner].len() {
            rows[owner].insert(gap, stop);
            best = best.min(best_cost(rows, rest, cost));
            rows[owner].remove(gap);
        }
    }
    best
}

#[test]
fn chain_and_regional_repair_share_score_limits_and_restore_interrupted_trials() {
    // Regret puts 1 back first (gap 5 or 10 versus 3), forcing both others
    // home. No pair can improve. Only the complete rotation can beat cost 8,
    // and when its first leg costs 10 even that improvement is impossible.
    // Mirror the prices, not the emitted move. In the reverse case the best
    // closure is the last sibling after both intermediate owners change roles.
    for (first_leg, reverse) in [(5, false), (5, true), (10, false), (10, true)] {
        let mut initial = initial_plan();
        initial.elements.truncate(6);
        initial.routes = vec![vec![0, 1], vec![2, 3], vec![4, 5]];
        let rotation = if reverse {
            [[0, 3], [2, 5], [4, 1]]
        } else {
            [[0, 5], [2, 1], [4, 3]]
        };
        let cost = move |row: &[usize]| match row {
            [_] | [0, 1] => 0,
            [2, 3] | [4, 5] => 4,
            _ if rotation.iter().any(|target| row == target) => {
                if row[1] == 1 {
                    first_leg
                } else {
                    1
                }
            }
            _ => 100,
        };
        let optimum = best_cost(&mut [vec![0], vec![2], vec![4]], &[1, 3, 5], &cost);
        assert_eq!(optimum, if first_leg == 5 { 7 } else { 8 });
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "rotation"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            move |row: &Vec<usize>| SoftScore::of(cost(row)),
            false,
        );
        let mut d = ScoreDirector::new(initial.clone(), (penalty,));
        let before = d.calculate_score();
        assert_eq!(before, SoftScore::of(-8));
        let selector = whole(Slot::from_static(native_slot(), 0));
        let mut state = selector.selector.new_stream_state();
        let mut cursor = selector.selector.open_cursor_with_stream_state(
            &mut state,
            &selector.providers,
            &d,
            MoveStreamContext::new(13, 3, None).with_adaptive_defaults(true),
        );
        let mut m = cursor.next_owned_candidate(d.working_solution()).unwrap();
        assert_eq!(m.telemetry_label(), "runtime_list_chain");
        // Freeze the emitted sources and all available destinations. Give the
        // control its full regret rounds, repaired score and descent window.
        const REGRET: u64 = 3 * 6 + 2 * 7 + 8;
        const CAP: u64 = REGRET + 1 + 32;
        for regional in [false, true] {
            if regional {
                let RuntimeListRecipe::GroupRuin { access, mut plan } = m.into_recipe() else {
                    panic!("expected a displacement plan")
                };
                assert_eq!(&plan.removed[..], &[(0, 1), (1, 1), (2, 1)]);
                plan.chain = false;
                plan.regional = true;
                plan.widen = true;
                m = RuntimeListMove::new(RuntimeListRecipe::GroupRuin { access, plan });
            }
            assert!(m.is_doable(&d));
            for limit in (0..8).chain([CAP]) {
                let mut budget = RepairBudget::new(&|| false, Some(limit));
                let undo = m.trial(&mut d, &mut budget);
                let steps = m.placements(&undo).unwrap();
                if limit < CAP {
                    assert!(budget.interrupted && budget.incomplete && steps.is_empty());
                    assert_eq!(budget.record.scores, limit);
                    assert_eq!(d.working_solution().routes, initial.routes);
                    assert_eq!(d.calculate_score(), before);
                } else {
                    assert!(!budget.interrupted && steps.len() == 3);
                    let score = d.calculate_score();
                    if regional {
                        assert!((REGRET + 2..=CAP).contains(&budget.record.scores));
                        assert_eq!(d.working_solution().routes, initial.routes);
                        assert_eq!(score, before);
                    } else {
                        assert_eq!(budget.record.scores, 8);
                        assert_eq!(d.working_solution().routes, rotation);
                        assert_eq!(score, SoftScore::of(-first_leg - 2));
                        assert_eq!(score.max(before), SoftScore::of(-optimum));
                    }
                    assert_eq!(score > before, !regional && first_leg == 5);
                }
                m.undo_trial(&mut d, undo, &mut budget.record.placements);
                assert_eq!(budget.record.placements.is_some(), limit == CAP);
                assert_eq!(d.working_solution().routes, initial.routes);
                assert_eq!(d.calculate_score(), before);
            }
        }
    }
}
