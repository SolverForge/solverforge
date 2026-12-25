use super::*;
#[allow(clippy::too_many_arguments)]
pub(super) fn probe<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    plan: &GroupRuinPlan,
    score_director: &mut D,
    control: &mut impl super::super::Control,
    values: &mut [Option<A::Element>],
    unit: std::ops::Range<usize>,
    owners: &[usize],
    lens: impl Fn(usize) -> usize,
) -> JointSearch<S::Score> {
    let mut trial = JointTrial::new(
        values[unit.start..unit.end]
            .iter_mut()
            .map(|value| value.take().expect("an unplaced member is held"))
            .collect(),
    );
    let search = search_joint_placement(
        owners,
        unit.len(),
        lens,
        plan.bounds,
        |entity, positions| trial.score(access, entity, positions, score_director, control),
    );
    for (slot, member) in values[unit.start..unit.end]
        .iter_mut()
        .zip(trial.into_members(access, score_director))
    {
        *slot = Some(member);
    }
    search
}
/// The members of one unit while its joint placements are scored.
///
/// Members stay in the list between trials: the search enumerates an
/// owner's placements in lexicographic order of positions, so consecutive
/// placements usually share the positions of their first members, and only
/// the members after the shared prefix are taken out and put back, in one
/// owner change per trial.
struct JointTrial<E> {
    // Each member, or `None` while it sits in `entity`'s list.
    members: SmallVec<[Option<E>; 4]>,
    entity: Option<usize>,
    // Positions of the inserted members, a prefix of the unit.
    positions: SmallVec<[usize; 4]>,
}

impl<E> JointTrial<E> {
    fn new(members: SmallVec<[E; 4]>) -> Self {
        Self {
            members: members.into_iter().map(Some).collect(),
            entity: None,
            positions: SmallVec::new(),
        }
    }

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
        if !control.edit() {
            return None;
        }
        if self.entity != Some(entity) {
            self.take_out(access, score_director);
        }
        let shared = self
            .positions
            .iter()
            .zip(positions)
            .take_while(|(inserted, wanted)| inserted == wanted)
            .count();
        let descriptor_index = access.descriptor_index();
        score_director.before_variable_changed(descriptor_index, entity);
        // Later members sit at higher positions, so they leave first.
        for member in (shared..self.positions.len()).rev() {
            self.members[member] = Some(access.list_remove(
                score_director.working_solution_mut(),
                entity,
                self.positions[member],
            ));
        }
        self.positions.truncate(shared);
        for (member, &position) in positions.iter().enumerate().skip(shared) {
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
        score_director.after_variable_changed(descriptor_index, entity);
        self.entity = Some(entity);
        control.score().then(|| score_director.calculate_score())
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

    /// Takes every member out of the list and hands them back in order.
    fn into_members<S, A, D>(mut self, access: &A, score_director: &mut D) -> SmallVec<[E; 4]>
    where
        S: PlanningSolution,
        A: ListRuinAccess<S, Element = E>,
        D: Director<S>,
    {
        self.take_out(access, score_director);
        self.members
            .into_iter()
            .map(|member| member.expect("every member is out of the list"))
            .collect()
    }
}
