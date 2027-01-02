//! Replay the exact insertions of a retained trial on its original revision.
use super::{ListRuinAccess, RuinSources, RuinUndo};
use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

impl RuinSources {
    pub(crate) fn replay<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
        &self,
        access: &A,
        placements: &RuinUndo,
        director: &mut D,
    ) {
        assert_eq!(self.position_count(), placements.len());
        let descriptor = access.descriptor_index();
        let mut values: SmallVec<[Option<A::Element>; 8]> =
            (0..placements.len()).map(|_| None).collect();
        let mut first = 0;
        // As in ruin_trial, remove backwards but retain the forward source index.
        for (owner, positions) in self {
            director.before_variable_changed(descriptor, owner);
            for (offset, &position) in positions.iter().enumerate().rev() {
                values[first + offset] =
                    Some(access.list_remove(director.working_solution_mut(), owner, position));
            }
            director.after_variable_changed(descriptor, owner);
            first += positions.len();
        }
        insert_members(access, &[], placements, director, &mut values, |rows, i| {
            rows[i].1
        });
    }
}

pub(crate) fn replay_placements<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    removed: &[(usize, usize)],
    units: &[u16],
    placements: &RuinUndo,
    director: &mut D,
) {
    assert_eq!(removed.len(), placements.len());
    let mut values = remove_members(access, removed, director, &mut ())
        .expect("committed replay cannot be interrupted");
    insert_members(
        access,
        units,
        placements,
        director,
        &mut values,
        |rows, i| rows[i].1,
    );
}

pub(super) fn insert_members<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    units: &[u16],
    placements: &RuinUndo,
    director: &mut D,
    values: &mut [Option<A::Element>],
    gap: impl Fn(&RuinUndo, usize) -> usize,
) {
    let descriptor = access.descriptor_index();
    let mut start = 0;

    while start < placements.len() {
        // A joint placement emits one notification pair for its entire unit.
        let end = start + unit_len(units, placements[start].2);
        let owner = placements[start].0;
        director.before_variable_changed(descriptor, owner);
        for i in start..end {
            let (destination, _, index) = placements[i];
            let position = gap(placements, i);
            assert_eq!(owner, destination);
            let value = values[index]
                .take()
                .expect("each removed value placed once");
            access.list_insert(director.working_solution_mut(), owner, position, value);
        }
        director.after_variable_changed(descriptor, owner);
        start = end;
    }
}
pub(super) fn remove_members<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    removed: &[(usize, usize)],
    score_director: &mut D,
    control: &mut impl super::Control,
) -> Option<SmallVec<[Option<A::Element>; 8]>> {
    let descriptor_index = access.descriptor_index();
    // Remove every member, later positions of an entity first.
    let mut order: SmallVec<[usize; 8]> = (0..removed.len()).collect();
    order.sort_unstable_by(|&left, &right| {
        let (left_entity, left_position) = removed[left];
        let (right_entity, right_position) = removed[right];
        left_entity
            .cmp(&right_entity)
            .then(right_position.cmp(&left_position))
    });
    let mut values: SmallVec<[Option<A::Element>; 8]> = (0..removed.len()).map(|_| None).collect();
    let mut current_entity = None;
    for (count, &index) in order.iter().enumerate() {
        if !control.poll() {
            if let Some(entity) = current_entity {
                score_director.after_variable_changed(descriptor_index, entity);
            }
            // Only the removed prefix belongs to the trial. Its reverse
            // already restores each owner's original positions in order.
            let originals = order[..count].iter().rev().map(|&i| {
                let (owner, position) = removed[i];
                (
                    owner,
                    position,
                    values[i].take().expect("removed prefix member"),
                )
            });
            super::ruin::insert_originals(access, originals, score_director);
            return None;
        }
        let (entity, position) = removed[index];
        if current_entity != Some(entity) {
            if let Some(previous) = current_entity {
                score_director.after_variable_changed(descriptor_index, previous);
            }
            score_director.before_variable_changed(descriptor_index, entity);
            current_entity = Some(entity);
        }
        values[index] =
            Some(access.list_remove(score_director.working_solution_mut(), entity, position));
    }
    if let Some(entity) = current_entity {
        score_director.after_variable_changed(descriptor_index, entity);
    }

    Some(values)
}
/// Regret can place the units in a different order than they were removed.
pub(super) fn unit_len(ends: &[u16], first: usize) -> usize {
    if ends.is_empty() {
        return 1;
    }
    let unit = ends.partition_point(|&end| usize::from(end) <= first);
    usize::from(ends[unit]) - first
}
