use super::*;
use crate::list_groups::{JointPlacements, Placement};

// Track only consecutive members of groups recreated in this trial. Later
// insertions can widen those gaps, even when the new unit is a singleton.
#[derive(Default)]
pub(super) struct PlacedGaps(SmallVec<[(usize, usize, usize); 4]>);

fn shifted(
    mut left: usize,
    mut right: usize,
    positions: &[usize],
    control: &mut impl super::super::Control,
) -> Option<(usize, usize)> {
    for &pos in positions {
        if !control.poll() {
            return None;
        }
        if pos > right {
            break;
        }
        left += usize::from(pos <= left);
        right += 1;
    }
    Some((left, right))
}

impl PlacedGaps {
    // On interruption the caller discards the entire repair, including these gaps.
    pub(super) fn insert(
        &mut self,
        owner: usize,
        positions: &[usize],
        control: &mut impl super::super::Control,
    ) -> bool {
        for (e, left, right) in &mut self.0 {
            if !control.poll() {
                return false;
            }
            if *e == owner {
                let Some(pair) = shifted(*left, *right, positions, control) else {
                    return false;
                };
                (*left, *right) = pair;
            }
        }
        for pair in positions.windows(2) {
            if !control.poll() {
                return false;
            }
            self.0.push((owner, pair[0], pair[1]));
        }
        true
    }

    fn allows(
        &self,
        owner: usize,
        positions: &[usize],
        max_gap: usize,
        control: &mut impl super::super::Control,
    ) -> Option<bool> {
        for &(e, left, right) in &self.0 {
            if !control.poll() {
                return None;
            }
            if e == owner {
                let (left, right) = shifted(left, right, positions, control)?;
                if right - left - 1 > max_gap {
                    return Some(false);
                }
            }
        }
        Some(true)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn probe<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    plan: &GroupRuinPlan,
    score_director: &mut D,
    control: &mut impl super::super::Control,
    members: &mut [Option<A::Element>],
    gaps: &PlacedGaps,
    owners: &[usize],
    sample: Option<usize>,
    lens: impl Fn(usize) -> usize,
) -> JointSearch<S::Score> {
    let mut trial = JointTrial {
        members,
        entity: None,
        positions: SmallVec::new(),
    };
    debug_assert!(trial.members.iter().all(Option::is_some));
    let search = JointPlacements::search_controlled(
        owners,
        trial.members.len(),
        lens,
        plan.bounds,
        sample,
        control,
        |c| c.poll(),
        |control, entity, positions, ranking| {
            if !control.edit() {
                return Placement::Stop;
            }
            let crosses_gap = if let Some(gap) = plan.bounds.max_member_gap() {
                let Some(allowed) = gaps.allows(entity, positions, gap, control) else {
                    return Placement::Stop;
                };
                !allowed
            } else {
                false
            };
            // A contiguous probe can split a previous pair even if the best
            // non-contiguous placement on this owner respects every gap.
            if crosses_gap && !ranking {
                return Placement::Excluded;
            }
            match trial.score(access, entity, positions, score_director, control) {
                None => Placement::Stop,
                Some(score) if crosses_gap => Placement::RankOnly(score),
                Some(score) => Placement::Scored(score),
            }
        },
    );
    trial.take_out(access, score_director);
    debug_assert!(trial.members.iter().all(Option::is_some));
    search
}
/// The members of one unit while its joint placements are scored.
///
/// Members stay in the list between trials: the search enumerates an
/// owner's placements in lexicographic order of positions, so consecutive
/// placements usually share the positions of their first members, and only
/// the members after the shared prefix are taken out and put back, in one
/// owner change per trial.
struct JointTrial<'a, E> {
    // Each member, or `None` while it sits in `entity`'s list.
    members: &'a mut [Option<E>],
    entity: Option<usize>,
    // Positions of the inserted members, a prefix of the unit.
    positions: SmallVec<[usize; 4]>,
}

impl<E> JointTrial<'_, E> {
    /// Places the members at `positions` of `entity` and scores the result.
    fn score<S, A, D>(
        &mut self,
        access: &A,
        entity: usize,
        positions: &[usize],
        score_director: &mut D,
        control: &mut impl super::super::Control,
    ) -> Option<S::Score>
    where
        S: PlanningSolution,
        A: ListRuinAccess<S, Element = E>,
        D: Director<S>,
    {
        if self.entity != Some(entity) {
            self.take_out(access, score_director);
        }
        let mut shared = 0;
        for (inserted, wanted) in self.positions.iter().zip(positions) {
            if !control.poll() {
                return None;
            }
            if inserted != wanted {
                break;
            }
            shared += 1;
        }
        let descriptor_index = access.descriptor_index();
        self.entity = Some(entity);
        score_director.before_variable_changed(descriptor_index, entity);
        // Keep the live prefix exact so take_out can unwind either partial loop.
        let complete = 'change: {
            while self.positions.len() > shared {
                if !control.poll() {
                    break 'change false;
                }
                let position = self.positions.pop().expect("nonempty suffix");
                self.members[self.positions.len()] = Some(access.list_remove(
                    score_director.working_solution_mut(),
                    entity,
                    position,
                ));
            }
            for (member, &position) in positions.iter().enumerate().skip(shared) {
                if !control.poll() {
                    break 'change false;
                }
                access.list_insert(
                    score_director.working_solution_mut(),
                    entity,
                    position,
                    self.members[member]
                        .take()
                        .expect("a member outside the list is held"),
                );
                self.positions.push(position);
            }
            true
        };
        score_director.after_variable_changed(descriptor_index, entity);
        (complete && control.score()).then(|| score_director.calculate_score())
    }

    /// Takes every inserted member out of the list.
    fn take_out<S, A, D>(&mut self, access: &A, score_director: &mut D)
    where
        S: PlanningSolution,
        A: ListRuinAccess<S, Element = E>,
        D: Director<S>,
    {
        let Some(entity) = self.entity.take() else {
            return;
        };
        if self.positions.is_empty() {
            return;
        }
        let descriptor_index = access.descriptor_index();
        score_director.before_variable_changed(descriptor_index, entity);
        for member in (0..self.positions.len()).rev() {
            self.members[member] = Some(access.list_remove(
                score_director.working_solution_mut(),
                entity,
                self.positions[member],
            ));
        }
        score_director.after_variable_changed(descriptor_index, entity);
        self.positions.clear();
    }
}

#[cfg(test)]
mod tests;
