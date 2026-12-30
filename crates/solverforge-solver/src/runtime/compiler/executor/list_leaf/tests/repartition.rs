use smallvec::smallvec;
use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

use super::super::move_access::RuntimeListMoveAccess;
use super::super::recipe::RuntimeListMoveUndo;
use super::super::spec::RuntimeListRecipe;
use super::super::RuntimeListMove;
use super::clone_tracking::{reset_solution_clones, solution_clones};
use super::support::{
    director, initial_plan, native_slot, static_slot, ListPlan, PositionMetric, Slot,
};
use crate::heuristic::r#move::list_kernel::Repartition;
use crate::heuristic::r#move::Move;

fn candidate(
    access: &RuntimeListMoveAccess<ListPlan, usize, PositionMetric, PositionMetric>,
    plan: Repartition,
) -> RuntimeListMove<'_, ListPlan, usize, PositionMetric, PositionMetric> {
    RuntimeListMove::new(RuntimeListRecipe::Repartition {
        access,
        plan: Box::new(plan),
    })
}

fn cycle() -> Repartition {
    Repartition {
        owners: smallvec![0, 2, 3],
        before: smallvec![2, 4, 4],
        after: smallvec![1, 1, 4],
        order: smallvec![2, 0, 3, 1],
    }
}

fn original() -> ListPlan {
    let mut p = initial_plan();
    p.routes = vec![vec![0, 1], vec![4, 5, 6, 7], vec![2, 3], vec![]];
    p
}

#[test]
fn group_ruin_retains_distinct_owners_for_effects_legality_and_tabu() {
    use crate::heuristic::r#move::list_kernel::GroupRuinPlan;
    let access = RuntimeListMoveAccess::from_slot(static_slot());
    let mut p = initial_plan();
    p.routes = (0..10).map(|i| vec![i, i + 10]).collect();
    p.elements = (0..20).collect();
    let d = director(p);
    for duplicate in [false, true] {
        let plan = GroupRuinPlan {
            removed: (0..10)
                .rev()
                .map(|i| (i, 0))
                .chain([(4, usize::from(!duplicate))])
                .collect(),
            unit_ends: (1..=11).collect(),
            bounds: Default::default(),
            regional: false,
            eliminate: false,
            widen: false,
            chain: false,
            skip_empty_destinations: false,
        };
        assert_eq!(plan.sorted_owners::<8>().len(), 10);
        let mov: RuntimeListMove<'_, _, _, PositionMetric, PositionMetric> =
            RuntimeListMove::new(RuntimeListRecipe::GroupRuin {
                access: &access,
                plan,
            });
        assert_eq!(mov.is_doable(&d), !duplicate);
        assert!(mov.entity_indices().iter().copied().eq(0..10));
        let mut affected = Vec::new();
        mov.for_each_affected_entity(&mut |edit| affected.push(edit.entity_index));
        assert_eq!(affected, mov.entity_indices());
        let sig = mov.tabu_signature(&d);
        assert!(sig
            .entity_tokens()
            .iter()
            .copied()
            .eq((0..10).map(|i| sig.scope().entity_token(i))));
    }
}

#[test]
fn repartition_inverts_order_boundaries_and_tabu_on_the_result() {
    let scored = || {
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "repartition"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            |r: &Vec<usize>| SoftScore::of(i64::from(r.as_slice() == [0, 3, 1])),
            false,
        );
        ScoreDirector::new(original(), (penalty,))
    };
    let access = RuntimeListMoveAccess::from_slot(static_slot());
    let mov = candidate(&access, cycle());
    let mut d = scored();
    let mut replica = scored();
    let baseline = d.calculate_score();
    assert_eq!(replica.calculate_score(), baseline);
    reset_solution_clones();
    assert!(mov.is_doable(&d));
    assert!(!mov.is_repair());
    let mut affected = Vec::new();
    mov.for_each_affected_entity(&mut |edit| affected.push(edit.entity_index));
    assert_eq!(affected, [0, 2, 3]);
    let sig = mov.tabu_signature(&d);
    assert_eq!(sig.entity_tokens().len(), 3);
    assert_eq!(sig.destination_value_tokens().len(), 4);
    let mut alternative = cycle();
    alternative.order.swap(1, 2);
    let other = candidate(&access, alternative);
    assert_ne!(
        mov.candidate_trace_identity(),
        other.candidate_trace_identity()
    );
    assert_ne!(sig.move_id(), other.tabu_signature(&d).move_id());
    let undo = mov.do_move(&mut d);
    assert!(matches!(undo, RuntimeListMoveUndo::None));
    assert!(!mov.left_solution_unchanged(&undo));
    assert!(!mov.left_lists_reversed(&undo, &d));
    assert_eq!(
        d.working_solution().routes,
        vec![vec![2], vec![4, 5, 6, 7], vec![], vec![0, 3, 1]]
    );
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
    let inverse = candidate(
        &access,
        Repartition {
            owners: smallvec![0, 2, 3],
            before: smallvec![1, 1, 4],
            after: smallvec![2, 4, 4],
            order: smallvec![1, 3, 0, 2],
        },
    );
    assert!(inverse.is_doable(&d));
    let reverse = inverse.tabu_signature(&d);
    assert_eq!(sig.undo_id(), reverse.move_id());
    assert_eq!(sig.move_id(), reverse.undo_id());
    mov.do_move(&mut replica);
    assert_eq!(
        replica.working_solution().routes,
        d.working_solution().routes
    );
    assert_eq!(replica.calculate_score(), d.calculate_score());
    mov.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, original().routes);
    assert_eq!(d.calculate_score(), baseline);
    mov.do_move(&mut d);
    assert_eq!(d.calculate_score(), SoftScore::of(-1));
    assert_eq!(solution_clones(), 0);
}

#[test]
fn repartition_rejects_malformed_stale_and_unchanged_owners() {
    let access = RuntimeListMoveAccess::from_slot(static_slot());
    let d = director(original());
    for plan in [
        Repartition {
            owners: smallvec![0, 0, 3],
            ..cycle()
        },
        Repartition {
            owners: smallvec![2, 0, 3],
            ..cycle()
        },
        Repartition {
            owners: smallvec![0, 2, 4],
            ..cycle()
        },
        Repartition {
            before: smallvec![1, 4, 4],
            ..cycle()
        },
        Repartition {
            after: smallvec![3, 1, 4],
            ..cycle()
        },
        Repartition {
            after: smallvec![1, 1, 3],
            ..cycle()
        },
        Repartition {
            order: smallvec![2, 0, 3, 3],
            ..cycle()
        },
        Repartition {
            order: smallvec![2, 0, 3, 64],
            ..cycle()
        },
        Repartition {
            after: smallvec![2, 2, 4],
            order: smallvec![0, 1, 3, 2],
            ..cycle()
        },
        Repartition {
            owners: smallvec![0],
            before: smallvec![2],
            after: smallvec![2],
            order: smallvec![1, 0],
        },
    ] {
        assert!(!candidate(&access, plan).is_doable(&d));
    }
}

#[test]
fn repartition_checks_partial_fixed_and_invalid_owners() {
    let d = director(original());
    type Binding = fn(&ListPlan, &usize) -> Option<usize>;
    let cases: [(Binding, bool); 4] = [
        (|_, _| None, true),
        (|_, &v| (v == 0).then_some(0), false),
        (|_, &v| (v == 0).then_some(3), true),
        (|_, &v| (v == 0).then_some(99), false),
    ];
    for (binding, legal) in cases {
        let slot = Slot::from_static(native_slot().with_element_owner_fn(Some(binding)), 0);
        let access = RuntimeListMoveAccess::from_slot(slot);
        assert_eq!(candidate(&access, cycle()).is_doable(&d), legal);
    }
    assert_eq!(d.working_solution().routes, original().routes);
}

#[test]
fn repartition_recognizes_only_whole_list_mirrors() {
    let access = RuntimeListMoveAccess::from_slot(static_slot());
    let mut d = director(initial_plan());
    let mov = candidate(
        &access,
        Repartition {
            owners: smallvec![0, 1],
            before: smallvec![4, 8],
            after: smallvec![4, 8],
            order: smallvec![3, 2, 1, 0, 7, 6, 5, 4],
        },
    );
    assert!(mov.is_doable(&d));
    let undo = mov.do_move(&mut d);
    assert!(mov.left_lists_reversed(&undo, &d));
    mov.undo_move(&mut d, undo);
    assert_eq!(d.working_solution().routes, initial_plan().routes);
}

#[test]
fn repartition_bounds_twelve_owners_and_sixty_four_values() {
    let access = RuntimeListMoveAccess::from_slot(static_slot());
    for (owners, n) in [(6, 64), (12, 64), (13, 64), (12, 65)] {
        let mut p = initial_plan();
        p.elements = (0..n).collect();
        p.routes = (0..owners - 1).map(|i| vec![i]).collect();
        p.routes.push((owners - 1..n).collect());
        let mut d = director(p);
        let ends = || (1..owners as u8).chain([n as u8]).collect();
        let mov = candidate(
            &access,
            Repartition {
                owners: (0..owners).collect(),
                before: ends(),
                after: ends(),
                order: (1..n as u8).chain([0]).collect(),
            },
        );
        let retained = mov.entity_indices().as_ptr();
        let allowed = owners <= 12 && n == 64;
        assert_eq!(mov.is_doable(&d), allowed);
        if allowed {
            let undo = mov.do_move(&mut d);
            assert!(d
                .working_solution()
                .routes
                .iter()
                .flatten()
                .copied()
                .eq((1..n).chain([0])));
            mov.undo_move(&mut d, undo);
            assert!(d
                .working_solution()
                .routes
                .iter()
                .flatten()
                .copied()
                .eq(0..n));
        }
        let RuntimeListRecipe::Repartition { plan, .. } = mov.into_recipe() else {
            unreachable!()
        };
        assert_eq!(retained, plan.owners.as_ptr());
    }
}
