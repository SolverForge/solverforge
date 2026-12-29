use super::super::*;
use crate::heuristic::r#move::segment_layout::{SegmentRelocationCoords, SegmentSwapCoords};
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::{ConstraintMetadata, Director, ListSplice};

#[derive(Clone, Debug, PartialEq)]
struct Routes([Vec<usize>; 2]);

impl PlanningSolution for Routes {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        None
    }
    fn set_score(&mut self, _: Option<SoftScore>) {
        unreachable!()
    }
}

type Cut = (usize, usize, usize, usize);

struct Recorder {
    working: Routes,
    previous: Routes,
    before: Vec<usize>,
    batch: Option<Vec<Cut>>,
}

impl Director<Routes> for Recorder {
    fn working_solution(&self) -> &Routes {
        &self.working
    }
    fn working_solution_mut(&mut self) -> &mut Routes {
        &mut self.working
    }
    fn calculate_score(&mut self) -> SoftScore {
        unreachable!()
    }
    fn solution_descriptor(&self) -> &SolutionDescriptor {
        unreachable!()
    }
    fn clone_working_solution(&self) -> Routes {
        unreachable!()
    }
    fn entity_count(&self, _: usize) -> Option<usize> {
        Some(2)
    }
    fn total_entity_count(&self) -> Option<usize> {
        Some(2)
    }
    fn constraint_metadata(&self) -> Vec<ConstraintMetadata<'_>> {
        vec![]
    }
    fn before_variable_changed(&mut self, descriptor: usize, owner: usize) {
        assert_eq!(descriptor, 7);
        assert_eq!(self.working, self.previous);
        self.before.push(owner);
    }
    fn after_variable_changed(&mut self, _: usize, _: usize) {
        panic!("expected one simultaneous splice batch");
    }
    fn after_list_splices(&mut self, descriptor: usize, cuts: &[ListSplice]) {
        assert_eq!(descriptor, 7);
        assert!(self.batch.is_none());
        let mut owners = self.before.drain(..);
        for group in cuts.chunk_by(|a, b| a.owner == b.owner) {
            let owner = group[0].owner;
            assert_eq!(owners.next(), Some(owner));
            let old = &mut self.previous.0[owner];
            let new = &self.working.0[owner];
            let mut rebuilt = Vec::new();
            let mut cursor = 0;
            for cut in group {
                rebuilt.extend_from_slice(&old[cursor..cut.start]);
                let offset = rebuilt.len();
                rebuilt.extend_from_slice(&new[offset..offset + cut.inserted]);
                cursor = cut.start + cut.removed;
            }
            rebuilt.extend_from_slice(&old[cursor..]);
            *old = rebuilt;
        }
        assert_eq!(owners.next(), None);
        assert_eq!(self.previous, self.working);
        self.batch = Some(
            cuts.iter()
                .map(|c| (c.owner, c.start, c.removed, c.inserted))
                .collect(),
        );
    }
}

fn routes() -> Routes {
    Routes([(0..128).collect(), (128..256).collect()])
}

fn round_trip(
    apply: impl FnOnce(&mut Recorder),
    forward: &[Cut],
    undo: impl FnOnce(&mut Recorder),
    inverse: &[Cut],
) {
    let mut d = Recorder {
        working: routes(),
        previous: routes(),
        before: vec![],
        batch: None,
    };
    apply(&mut d);
    assert_eq!(d.batch.take().as_deref(), Some(forward));
    assert_ne!(d.working, routes());
    undo(&mut d);
    assert_eq!(d.batch.as_deref(), Some(inverse));
    assert_eq!(d.working, routes());
}

fn len(s: &Routes, i: usize) -> usize {
    s.0[i].len()
}
fn get(s: &Routes, i: usize, p: usize) -> Option<usize> {
    s.0[i].get(p).copied()
}

fn windows() -> StaticListWindowAccess<Routes, usize> {
    StaticListWindowAccess {
        list_len: len,
        list_get: get,
        variable_name: "route",
        descriptor_index: 7,
        sublist_remove: |s, i, a, b| s.0[i].drain(a..b).collect(),
        sublist_insert: |s, i, p, v| {
            s.0[i].splice(p..p, v);
        },
    }
}

#[test]
fn changes_preserve_long_untouched_gap_and_reverse_owner_order_on_undo() {
    let access = StaticListChangeAccess {
        list_len: len,
        list_get: get,
        variable_name: "route",
        descriptor_index: 7,
        list_remove: |s, i, p| Some(s.0[i].remove(p)),
        list_insert: |s, i, p, v| s.0[i].insert(p, v),
    };
    for (destination_entity, inverse) in [
        (1, [(1, 2, 0, 1), (1, 127, 1, 0)]),
        (0, [(0, 128, 1, 0), (1, 2, 0, 1)]),
    ] {
        let c = ChangeCoordinates {
            source_entity: 1,
            source_position: 2,
            destination_entity,
            destination_position: 128,
        };
        round_trip(
            |d| change_do_move(&access, c, d),
            &[(1, 2, 1, 0), (destination_entity, 128, 0, 1)],
            |d| change_undo_move(&access, c, d),
            &inverse,
        );
    }
    for (owner, forward, inverse) in [
        (
            1,
            [(1, 0, 0, 4), (1, 120, 4, 0)],
            [(1, 0, 4, 0), (1, 124, 0, 4)],
        ),
        (
            0,
            [(1, 120, 4, 0), (0, 0, 0, 4)],
            [(0, 0, 4, 0), (1, 120, 0, 4)],
        ),
    ] {
        let c = SegmentRelocationCoords::new(1, 120, 124, owner, 0);
        round_trip(
            |d| sublist_change_do_move(&windows(), c, d),
            &forward,
            |d| sublist_change_undo_move(&windows(), c, d),
            &inverse,
        );
    }
}

#[test]
fn unequal_sublist_swaps_use_original_offsets_in_each_direction() {
    for (owner, forward, inverse) in [
        (
            1,
            [(1, 2, 3, 5), (1, 100, 5, 3)],
            [(1, 2, 5, 3), (1, 102, 3, 5)],
        ),
        (
            0,
            [(1, 100, 5, 3), (0, 2, 3, 5)],
            [(1, 100, 3, 5), (0, 2, 5, 3)],
        ),
    ] {
        let c = SegmentSwapCoords::new(1, 100, 105, owner, 2, 5);
        round_trip(
            |d| sublist_swap_do_move(&windows(), c, d),
            &forward,
            |d| sublist_swap_undo_move(&windows(), c, d),
            &inverse,
        );
    }
}

#[test]
fn swaps_and_reversal_reconstruct_both_self_inverse_batches() {
    let access = StaticListSwapAccess {
        list_len: len,
        list_get: get,
        variable_name: "route",
        descriptor_index: 7,
        list_set: |s, i, p, v| s.0[i][p] = v,
    };
    for (second_entity, cuts) in [
        (1, [(1, 2, 1, 1), (1, 100, 1, 1)]),
        (0, [(1, 100, 1, 1), (0, 2, 1, 1)]),
    ] {
        let c = SwapCoordinates {
            first_entity: 1,
            first_position: 100,
            second_entity,
            second_position: 2,
        };
        let swap = |d: &mut Recorder| swap_do_move(&access, c, d);
        round_trip(swap, &cuts, swap, &cuts);
    }
    let pairs = [(1, 100, 2), (0, 3, 4)];
    let owners = multi_swap_entity_indices(&pairs);
    let cuts = [(1, 2, 1, 1), (1, 100, 1, 1), (0, 3, 1, 1), (0, 4, 1, 1)];
    round_trip(
        |d| multi_swap_do_move(&access, &pairs, &owners, d),
        &cuts,
        |d| multi_swap_undo_move(&access, &pairs, &owners, d),
        &cuts,
    );
    let reverse = StaticListReverseAccess {
        list_len: len,
        list_get: get,
        variable_name: "route",
        descriptor_index: 7,
        list_reverse: |s, i, a, b| s.0[i][a..b].reverse(),
    };
    let c = ReverseCoordinates {
        entity: 1,
        start: 5,
        end: 16,
    };
    let flip = |d: &mut Recorder| reverse_do_move(&reverse, c, d);
    round_trip(flip, &[(1, 5, 11, 11)], flip, &[(1, 5, 11, 11)]);
}
