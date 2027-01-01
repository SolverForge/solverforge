//! Compare the same three displaced stops with regional regret plus descent.
use super::super::super::super::RuntimeListMove;
use super::*;

#[test]
fn chain_and_regional_repair_share_score_limits_and_restore_interrupted_trials() {
    // Regret puts 1 back first (gap 5 or 10 versus 3), forcing 5 and then 3
    // home. No pair can improve. Only the complete rotation can beat cost 8,
    // and when its first leg costs 10 even that improvement is impossible.
    for first_leg in [5, 10] {
        let mut initial = initial_plan();
        initial.elements.truncate(6);
        initial.routes = vec![vec![0, 1], vec![2, 3], vec![4, 5]];
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "rotation"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            move |row: &Vec<usize>| {
                SoftScore::of(match row.as_slice() {
                    [_] | [0, 1] => 0,
                    [2, 3] | [4, 5] => 4,
                    [2, 1] => first_leg,
                    [4, 3] | [0, 5] => 1,
                    _ => 100,
                })
            },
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
            for limit in [0, 1, 7, CAP] {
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
                        assert_eq!(d.working_solution().routes, [[0, 5], [2, 1], [4, 3]]);
                        assert_eq!(score, SoftScore::of(-first_leg - 2));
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
