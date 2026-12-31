//! Score consecutive insertions while keeping the element in the list.
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::super::{Control, TrialAdvance};

pub(super) fn best<S, A, D, const NATIVE: bool>(
    access: &A,
    director: &mut D,
    owner: usize,
    len: usize,
    element: A::Element,
    control: &mut impl Control,
) -> (A::Element, Option<(usize, S::Score)>)
where
    S: PlanningSolution,
    A: TrialAdvance<S, NATIVE>,
    D: Director<S>,
{
    if !control.poll() || !control.edit() {
        return (element, None);
    }
    let descriptor = access.descriptor_index();
    director.before_variable_changed(descriptor, owner);
    access.list_insert(director.working_solution_mut(), owner, 0, element);
    let mut position = 0;
    let mut best = None;
    loop {
        director.after_variable_changed(descriptor, owner);
        let score = control.score().then(|| director.calculate_score());
        director.before_variable_changed(descriptor, owner);
        let Some(score) = score else { break };
        if best.is_none_or(|(_, previous)| score > previous) {
            best = Some((position, score));
        }
        if position == len || !control.poll() || !control.edit() {
            break;
        }
        access.advance(director.working_solution_mut(), owner, position);
        position += 1;
    }
    // Even when a score or edit is denied, the current insertion is live.
    let element = access.list_remove(director.working_solution_mut(), owner, position);
    director.after_variable_changed(descriptor, owner);
    (element, best)
}
