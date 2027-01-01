use super::*;
use crate::builder::context::scalar::group::ScalarGroupMemberBinding;
use crate::descriptor::collect_bindings;
use crate::heuristic::selector::scalar_neighborhood::tests::{descriptor, scalar_director, slot};
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::ScalarCandidate;

#[test]
fn provider_scans_and_ranking_discard_interrupted_batches_and_keep_ties_in_order() {
    const ROWS: usize = GENERATION_POLL_INTERVAL * 2;
    let mut member = ScalarGroupMemberBinding::from_dynamic_slot(slot());
    member.canonicalize_dynamic_slot(slot()).unwrap();
    let group = ScalarGroupBinding {
        group_name: "dynamic",
        limits: ScalarGroupLimits::new(),
        kind: ScalarGroupBindingKind::Candidates {
            members: vec![member],
            candidate_provider: |_, _| {
                let target = ScalarTarget::from_descriptor_index(0, "value");
                (0..ROWS)
                    .rev()
                    .map(|row| {
                        ScalarCandidate::new("rank", vec![target.set(row, Some(0))])
                            .with_construction_entity_order_key((row % 3) as i64)
                    })
                    .collect()
            },
        },
    };
    let bindings: Vec<_> = collect_bindings(&descriptor())
        .into_iter()
        .map(ResolvedVariableBinding::new)
        .collect();
    let director = scalar_director(vec![None; ROWS], vec![0]);
    let mut placer = ScalarGroupPlacer::new(
        0,
        &group,
        &bindings,
        ScalarGroupLimits::new(),
        ConstructionHeuristicType::FirstFit,
        ConstructionObligation::AssignWhenCandidateExists,
        false,
    );
    // Measure the identical unranked scan through the first handout. The
    // ranked path must still be sorting after this many polls.
    let mut scan_polls = 0;
    assert!(placer
        .open_cursor(&director)
        .next_placement(
            &director,
            |_| false,
            || {
                scan_polls += 1;
                false
            }
        )
        .is_some());
    assert!(scan_polls > ROWS + 3);
    placer.heuristic = ConstructionHeuristicType::FirstFitDecreasing;
    for stop_at in [scan_polls / 2, scan_polls + 1] {
        let mut cursor = placer.open_cursor(&director);
        let mut polls = 0;
        assert!(cursor
            .next_placement(
                &director,
                |_| panic!("interrupted provider batch escaped"),
                || {
                    polls += 1;
                    polls == stop_at
                }
            )
            .is_none());
        assert_eq!(polls, stop_at);
        // A pause is not exhaustion: the same cursor must restart the batch.
        let first = cursor
            .next_placement(&director, |_| false, || false)
            .unwrap();
        assert_eq!(
            first.construction_target().scalar_slots(),
            [bindings[0].slot_id(ROWS - 3)]
        );
    }

    let mut cursor = placer.open_cursor(&director);
    for rank in (0..3).rev() {
        for row in (0..ROWS).rev().filter(|row| row % 3 == rank) {
            let placement = cursor
                .next_placement(&director, |_| false, || false)
                .unwrap();
            assert_eq!(
                placement.construction_target().scalar_slots(),
                [bindings[0].slot_id(row)]
            );
        }
    }
    assert!(cursor
        .next_placement(&director, |_| false, || false)
        .is_none());
}
