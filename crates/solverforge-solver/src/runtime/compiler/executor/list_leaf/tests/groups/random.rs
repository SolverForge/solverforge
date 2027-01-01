//! Random selection can revisit both a group and its fixed destination.
use super::super::super::emission::RuntimeListEmitter;
use super::*;
use crate::heuristic::selector::list_kernel::{GroupChangeCursor, GroupSnapshot};
use crate::list_placement::OwnerRestriction;

#[test]
fn random_relocations_keep_sources_until_the_last_draw() {
    let (providers, slots) = Slot::collect(vec![grouped_slot(pairs)]);
    let mut director = director(initial_plan());
    for restriction in [OwnerRestriction::Unrestricted, OwnerRestriction::Fixed(0)] {
        let mut repeated = false;
        for seed in 0..32 {
            let open = || {
                GroupChangeCursor::<ListPlan, _>::new(
                    RuntimeListEmitter::new(slots[0].bind(&providers), false),
                    [0, 2]
                        .into_iter()
                        .map(|start| GroupSnapshot {
                            members: [(0, start), (0, start + 1)].into_iter().collect(),
                            restriction,
                        })
                        .collect(),
                    vec![4, 4],
                    MoveStreamContext::new(0, seed, None)
                        .with_selection_order(SelectionOrder::Random),
                    Some(0),
                    0,
                )
            };
            let expected = open().remaining_count();
            let mut cursor = open();
            let mut seen = [0; 2];
            while let Some(candidate) = cursor.pull(&mut ()) {
                let RuntimeListRecipe::GroupChange { coordinates, .. } = candidate.recipe() else {
                    panic!("expected a group relocation");
                };
                assert_eq!(coordinates.sources.len(), 2);
                seen[coordinates.sources[0].1 / 2] += 1;
                assert!(candidate.is_doable(&director));
                let undo = candidate.do_move(&mut director);
                candidate.undo_move(&mut director, undo);
                assert_eq!(director.working_solution().routes, initial_plan().routes);
            }
            assert_eq!(seen.iter().sum::<usize>(), expected, "seed {seed}");
            repeated |= seen.iter().any(|&count| {
                count
                    > if restriction == OwnerRestriction::Fixed(0) {
                        3
                    } else {
                        10
                    }
            });
        }
        assert!(repeated);
    }
}
