//! Joint placement of a group's members into one list.
//!
//! A placement is the members' final positions in the destination list,
//! strictly increasing in declared order: inserting the members in that
//! order at those positions produces exactly that list. Other elements may
//! sit between members.

use std::num::NonZeroU8;

use smallvec::SmallVec;

/// Final positions of a group's members in one destination list.
pub(crate) type JointPositions = SmallVec<[usize; 4]>;

/// Member distance of the default grouped ruin and recreate.
pub(crate) const DEFAULT_GROUP_MEMBER_DISTANCE: NonZeroU8 = NonZeroU8::new(7).unwrap();
/// Owner shortlist of the default grouped ruin and recreate, and of the
/// default construction of a list with element groups.
pub(crate) const DEFAULT_GROUP_OWNERS: NonZeroU8 = NonZeroU8::new(4).unwrap();

/// Bounds on the joint placements tried for one group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
///
/// Stored as the configured bytes, so specs and plans holding it keep their
/// size.
pub(crate) struct JointBounds {
    /// Most positions from one member to the next; `None` tries every
    /// placement.
    max_member_distance: Option<NonZeroU8>,
    /// Most destination owners tried with every placement. When it is
    /// smaller than the candidate owners, each owner first gets the group
    /// placed contiguously at every position, and only the owners with the
    /// best contiguous score go on to the full search.
    max_owners: Option<NonZeroU8>,
}

impl JointBounds {
    /// Bounds from the configured member distance and owner shortlist.
    pub(crate) fn from_config(
        max_member_distance: Option<NonZeroU8>,
        max_group_owners: Option<NonZeroU8>,
    ) -> Self {
        Self {
            max_member_distance,
            max_owners: max_group_owners,
        }
    }

    /// Most other elements between two consecutive members.
    pub(crate) fn max_member_gap(self) -> Option<usize> {
        self.max_member_distance.map(member_gap)
    }

    /// Most owners tried with every placement.
    pub(crate) fn max_owners(self) -> Option<usize> {
        self.max_owners.map(|owners| usize::from(owners.get()))
    }
}

/// The other elements allowed between two members `distance` positions apart.
pub(crate) fn member_gap(distance: NonZeroU8) -> usize {
    usize::from(distance.get()) - 1
}

/// Every joint placement of `member_count` members into a list holding
/// `list_len` other elements, in lexicographic order of positions.
#[derive(Debug)]
pub(crate) struct JointPlacements {
    list_len: usize,
    max_gap: usize,
    positions: JointPositions,
    started: bool,
}

impl JointPlacements {
    #[cfg(test)]
    pub(crate) fn new(member_count: usize, list_len: usize, max_member_gap: Option<usize>) -> Self {
        Self::new_controlled(member_count, list_len, max_member_gap, || true).unwrap()
    }

    pub(crate) fn new_controlled(
        member_count: usize,
        list_len: usize,
        max_member_gap: Option<usize>,
        mut poll: impl FnMut() -> bool,
    ) -> Result<Self, ()> {
        let mut positions = JointPositions::new();
        fill_range(&mut positions, 0, member_count, &mut poll)?;
        Ok(Self {
            list_len,
            max_gap: max_member_gap.unwrap_or(usize::MAX),
            positions,
            started: false,
        })
    }

    /// The next placement, or `None` once every placement was yielded.
    #[cfg(test)]
    #[allow(clippy::should_implement_trait)]
    pub(crate) fn next(&mut self) -> Option<&[usize]> {
        self.next_controlled(|| true).unwrap()
    }

    /// Discard the cursor on interruption: a suffix may be partially reset.
    pub(crate) fn next_controlled(
        &mut self,
        mut poll: impl FnMut() -> bool,
    ) -> Result<Option<&[usize]>, ()> {
        let count = self.positions.len();
        if count == 0 {
            return Ok(None);
        }
        if self.started {
            let Some((index, raised)) = self.next_raise(&mut poll)? else {
                return Ok(None);
            };
            self.positions.truncate(index);
            fill_range(&mut self.positions, raised, count - index, &mut poll)?;
        }
        self.started = true;
        Ok(Some(&self.positions))
    }

    fn next_raise(&self, poll: &mut impl FnMut() -> bool) -> Result<Option<(usize, usize)>, ()> {
        for index in (0..self.positions.len()).rev() {
            if !poll() {
                return Err(());
            }
            let raised = self.positions[index] + 1;
            let within_list = raised <= self.list_len + index;
            let within_gap = index == 0 || raised - self.positions[index - 1] - 1 <= self.max_gap;
            if within_list && within_gap {
                return Ok(Some((index, raised)));
            }
        }
        Ok(None)
    }

    // Keep the scored buffer and prepare its successor in the displaced
    // buffer. Only the prefix before the raised member survives the step.
    fn retain_current(
        &mut self,
        saved: &mut JointPositions,
        poll: &mut impl FnMut() -> bool,
    ) -> Result<(), ()> {
        let next = self.next_raise(poll)?;
        std::mem::swap(saved, &mut self.positions);
        self.positions.clear();
        if let Some((index, raised)) = next {
            self.positions.reserve(saved.len());
            for &position in &saved[..index] {
                if !poll() {
                    return Err(());
                }
                self.positions.push(position);
            }
            fill_range(&mut self.positions, raised, saved.len() - index, poll)?;
        }
        self.started = false;
        Ok(())
    }

    /// Strictly increasing positions have no gaps exactly when their span is minimal.
    pub(crate) fn is_contiguous(positions: &[usize]) -> bool {
        positions.len() < 2 || positions[positions.len() - 1] - positions[0] == positions.len() - 1
    }
}

fn fill_range(
    positions: &mut JointPositions,
    start: usize,
    count: usize,
    poll: &mut impl FnMut() -> bool,
) -> Result<(), ()> {
    positions.reserve(count);
    for i in 0..count {
        if !poll() {
            return Err(());
        }
        positions.push(start + i);
    }
    Ok(())
}

/// The best placement found for a group.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct JointChoice<Sc> {
    pub(crate) entity: usize,
    pub(crate) positions: JointPositions,
    pub(crate) score: Sc,
}

/// Outcome of a joint placement search.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum JointSearch<Sc> {
    /// Enumeration or evaluation asked to stop.
    Interrupted,
    /// Every bounded placement was scored: the best one, and the best score
    /// of every other placement (for regret).
    Done {
        best: Option<JointChoice<Sc>>,
        second: Option<Sc>,
    },
}

struct Tracker<Sc> {
    best: Option<JointChoice<Sc>>,
    second: Option<Sc>,
}

impl<Sc: Copy + Ord> Tracker<Sc> {
    fn improved(&mut self, entity: usize, score: Sc) -> Option<&mut JointPositions> {
        if let Some(best) = &self.best {
            if score <= best.score {
                if self.second.is_none_or(|second| score > second) {
                    self.second = Some(score);
                }
                return None;
            }
            self.second = Some(best.score);
        }
        let best = self.best.get_or_insert_with(|| JointChoice {
            entity,
            positions: JointPositions::new(),
            score,
        });
        best.entity = entity;
        best.score = score;
        Some(&mut best.positions)
    }
}

/// Scores the bounded joint placements of a `member_count`-member group on
/// `owners`, best first by score; ties keep the earliest placement.
///
/// `eval(entity, positions)` scores one placement, or returns `None` to stop
/// the search.
#[cfg(test)]
pub(crate) fn search_joint_placement<Sc: Copy + Ord>(
    owners: &[usize],
    member_count: usize,
    list_len: impl FnMut(usize) -> usize,
    bounds: JointBounds,
    mut eval: impl FnMut(usize, &[usize]) -> Option<Sc>,
) -> JointSearch<Sc> {
    search_eligible_placement(
        owners,
        member_count,
        list_len,
        bounds,
        None,
        |owner, positions, _| eval(owner, positions).map_or(Placement::Stop, Placement::Scored),
    )
}

pub(crate) enum Placement<Sc> {
    Scored(Sc),
    /// A contiguous probe can rank an owner without being a legal insertion.
    RankOnly(Sc),
    Excluded,
    Stop,
}

// Owners arrive in declaration order. Insert after equal scores, so ties
// never evict an earlier owner. Discard before inserting to stay within the
// configured limit even when the last owner wins.
pub(super) fn retain_owner<Sc: Ord>(
    ranked: &mut SmallVec<[(Sc, usize); 16]>,
    limit: usize,
    score: Sc,
    rank: usize,
) {
    let at = ranked.partition_point(|(other, _)| *other >= score);
    if at == limit {
        return;
    }
    if ranked.len() == limit {
        ranked.pop();
    }
    ranked.insert(at, (score, rank));
}

/// The third callback argument marks contiguous owner-ranking probes.
/// Rank-only scores never compete for the winner or the regret runner-up.
#[cfg(test)]
pub(crate) fn search_eligible_placement<Sc: Copy + Ord>(
    owners: &[usize],
    member_count: usize,
    list_len: impl FnMut(usize) -> usize,
    bounds: JointBounds,
    singleton_limit: Option<usize>,
    mut eval: impl FnMut(usize, &[usize], bool) -> Placement<Sc>,
) -> JointSearch<Sc> {
    JointPlacements::search_controlled(
        owners,
        member_count,
        list_len,
        bounds,
        singleton_limit,
        &mut (),
        |_| true,
        |_, entity, positions, ranking| eval(entity, positions, ranking),
    )
}

impl JointPlacements {
    /// Share the evaluator's control without charging edits or scores for enumeration.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn search_controlled<Sc: Copy + Ord, C>(
        owners: &[usize],
        member_count: usize,
        list_len: impl FnMut(usize) -> usize,
        bounds: JointBounds,
        singleton_limit: Option<usize>,
        control: &mut C,
        poll: impl FnMut(&mut C) -> bool,
        eval: impl FnMut(&mut C, usize, &[usize], bool) -> Placement<Sc>,
    ) -> JointSearch<Sc> {
        search(
            owners,
            member_count,
            list_len,
            bounds,
            singleton_limit,
            control,
            poll,
            eval,
        )
        .unwrap_or(JointSearch::Interrupted)
    }
}

#[allow(clippy::too_many_arguments)]
fn search<Sc: Copy + Ord, C>(
    owners: &[usize],
    member_count: usize,
    mut list_len: impl FnMut(usize) -> usize,
    bounds: JointBounds,
    singleton_limit: Option<usize>,
    control: &mut C,
    mut poll: impl FnMut(&mut C) -> bool,
    mut eval: impl FnMut(&mut C, usize, &[usize], bool) -> Placement<Sc>,
) -> Result<JointSearch<Sc>, ()> {
    let mut tracker = Tracker {
        best: None,
        second: None,
    };
    let shortlist = bounds
        .max_owners()
        .filter(|&max_owners| member_count > 1 && max_owners < owners.len());
    let Some(max_owners) = shortlist else {
        for &entity in owners {
            if !poll(control) {
                return Err(());
            }
            let len = list_len(entity);
            if let Some(count) = singleton_limit.filter(|&count| member_count == 1 && count <= len)
            {
                for i in 0..count {
                    let position = (i as u128 * len as u128 / (count - 1).max(1) as u128) as usize;
                    let positions: JointPositions = smallvec::smallvec![position];
                    match eval(control, entity, &positions, false) {
                        Placement::Scored(score) => {
                            if let Some(saved) = tracker.improved(entity, score) {
                                *saved = positions;
                            }
                        }
                        Placement::Excluded | Placement::RankOnly(_) => continue,
                        Placement::Stop => return Err(()),
                    }
                }
                continue;
            }
            let mut placements = JointPlacements::new_controlled(
                member_count,
                len,
                bounds.max_member_gap(),
                || poll(control),
            )?;
            while let Some(positions) = placements.next_controlled(|| poll(control))? {
                let score = match eval(control, entity, positions, false) {
                    Placement::Scored(score) => score,
                    Placement::Excluded | Placement::RankOnly(_) => continue,
                    Placement::Stop => return Err(()),
                };
                if let Some(saved) = tracker.improved(entity, score) {
                    placements.retain_current(saved, &mut || poll(control))?;
                }
            }
        }
        return Ok(JointSearch::Done {
            best: tracker.best,
            second: tracker.second,
        });
    };

    // Contiguous placements rank the owners.
    let mut ranked: SmallVec<[(Sc, usize); 16]> = SmallVec::new();
    let mut positions = JointPositions::new();
    for (rank, &entity) in owners.iter().enumerate() {
        let len = list_len(entity);
        let mut owner_best = None;
        for start in 0..=len {
            positions.clear();
            fill_range(&mut positions, start, member_count, &mut || poll(control))?;
            let score = match eval(control, entity, &positions, true) {
                Placement::Scored(score) => {
                    // The next ranking probe starts from a fresh range.
                    if let Some(saved) = tracker.improved(entity, score) {
                        std::mem::swap(saved, &mut positions);
                    }
                    score
                }
                Placement::RankOnly(score) => score,
                Placement::Excluded => continue,
                Placement::Stop => return Err(()),
            };
            if owner_best.is_none_or(|best| score > best) {
                owner_best = Some(score);
            }
        }
        if let Some(score) = owner_best {
            retain_owner(&mut ranked, max_owners, score, rank);
        }
    }
    // With no gaps the ranking pass already visited every placement.
    // Re-enumerating them would never enter the interruptible evaluator.
    if bounds.max_member_gap() == Some(0) {
        return Ok(JointSearch::Done {
            best: tracker.best,
            second: tracker.second,
        });
    }
    ranked.sort_unstable_by_key(|&(_, rank)| rank);
    for (_, rank) in ranked {
        let entity = owners[rank];
        let mut placements = JointPlacements::new_controlled(
            member_count,
            list_len(entity),
            bounds.max_member_gap(),
            || poll(control),
        )?;
        while let Some(positions) = placements.next_controlled(|| poll(control))? {
            if JointPlacements::is_contiguous(positions) {
                continue;
            }
            let score = match eval(control, entity, positions, false) {
                Placement::Scored(score) => score,
                Placement::Excluded | Placement::RankOnly(_) => continue,
                Placement::Stop => return Err(()),
            };
            if let Some(saved) = tracker.improved(entity, score) {
                placements.retain_current(saved, &mut || poll(control))?;
            }
        }
    }
    Ok(JointSearch::Done {
        best: tracker.best,
        second: tracker.second,
    })
}

#[cfg(test)]
mod tests;
