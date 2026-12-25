//! Replay the exact insertions of a retained trial on its original revision.
use super::{group_ruin::remove_members, ListRuinAccess, RuinUndo};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

pub(crate) fn replay_placements<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    removed: &[(usize, usize)],
    units: &[u16],
    placements: &RuinUndo,
    director: &mut D,
) {
    assert_eq!(removed.len(), placements.len());
    let mut values = remove_members(access, removed, director);
    let descriptor = access.descriptor_index();
    let mut start = 0;
    let mut ends = units.iter();
    while start < placements.len() {
        // A joint placement emits one notification pair for its entire unit.
        let end = ends.next().map_or(start + 1, |&end| usize::from(end));
        let owner = placements[start].0;
        director.before_variable_changed(descriptor, owner);
        for &(destination, position, index) in &placements[start..end] {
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
