//! Declared element groups of one list variable, keyed by element source key.

use crate::heuristic::r#move::list_kernel::MemberCoordinates;
use crate::stats::choice::Observe;
use std::borrow::Borrow;
use std::collections::HashMap;

/// The groups a list variable's `element_group_fn` declares.
///
/// Only groups of two or more members are kept: an element whose hook
/// answer is empty, or only the element itself, moves alone exactly as
/// without groups. Members keep the hook's order.
#[derive(Debug, Default)]
pub(crate) struct ListElementGroups {
    group_by_key: HashMap<usize, usize>,
    member_offsets: Vec<usize>,
    member_keys: Vec<usize>,
}

impl ListElementGroups {
    /// Reads every element's group through `members_of`.
    ///
    /// `element_at` yields a frozen reference or an owned local. Both hooks
    /// borrow it; `members_of` appends owned group members. Panics when
    /// two elements disagree about a group, because moves keyed on one
    /// answer would then split or duplicate members of the other.
    #[cfg(test)]
    pub(crate) fn from_hook<E, T: Borrow<E>>(
        element_count: usize,
        element_at: impl FnMut(usize) -> Option<T>,
        key_of: impl FnMut(&E) -> usize,
        members_of: impl FnMut(&E, &mut Vec<E>),
    ) -> Self {
        Self::scan_from_hook(element_count, element_at, key_of, members_of, &mut ())
            .expect("uninterrupted scan")
    }
    pub(crate) fn scan_from_hook<E, T: Borrow<E>>(
        element_count: usize,
        mut element_at: impl FnMut(usize) -> Option<T>,
        mut key_of: impl FnMut(&E) -> usize,
        mut members_of: impl FnMut(&E, &mut Vec<E>),
        work: &mut impl Observe,
    ) -> Option<Self> {
        let mut groups = Self::default();
        let mut scratch = Vec::new();
        for index in 0..element_count {
            if work.stopped() {
                return None;
            }
            let Some(element) = element_at(index) else {
                continue;
            };
            let element = element.borrow();
            let key = key_of(element);
            scratch.clear();
            members_of(element, &mut scratch);
            if let Some(&group) = groups.group_by_key.get(&key) {
                let members = groups.members(group);
                let mut agrees = members.len() == scratch.len();
                for (i, member) in scratch.iter().enumerate() {
                    if work.stopped() {
                        return None;
                    }
                    agrees &= members.get(i) == Some(&key_of(member));
                }
                assert!(
                    agrees,
                    "element group of element {key} disagrees with what another member declared: {members:?}"
                );
                continue;
            }
            if scratch.len() < 2 {
                if let Some(member) = scratch.first() {
                    if work.stopped() {
                        return None;
                    }
                    let member_key = key_of(member);
                    assert!(
                        member_key == key,
                        "element {key} declares a one-member group of element {member_key}"
                    );
                }
                continue;
            }
            let start = groups.member_keys.len();
            groups.member_keys.reserve(scratch.len());
            let mut contains_key = false;
            for member in &scratch {
                if work.stopped() {
                    return None;
                }
                let member_key = key_of(member);
                contains_key |= member_key == key;
                groups.member_keys.push(member_key);
            }
            let keys = &groups.member_keys[start..];
            assert!(
                contains_key,
                "element group of element {key} does not contain it: {keys:?}"
            );
            let group = groups.member_offsets.len().saturating_sub(1);
            if groups.member_offsets.is_empty() {
                groups.member_offsets.push(0);
            }
            for &member in keys {
                if work.stopped() {
                    return None;
                }
                let previous = groups.group_by_key.insert(member, group);
                assert!(
                    previous != Some(group),
                    "element group of element {key} lists member {member} twice"
                );
                assert!(
                    previous.is_none(),
                    "element {member} belongs to two element groups"
                );
            }
            groups.member_offsets.push(groups.member_keys.len());
        }
        Some(groups)
    }

    /// Whether no group has two or more members.
    pub(crate) fn is_empty(&self) -> bool {
        self.member_keys.is_empty()
    }

    /// Number of groups.
    pub(crate) fn group_count(&self) -> usize {
        self.member_offsets.len().saturating_sub(1)
    }

    /// The group holding the element with this source key.
    pub(crate) fn group_of_key(&self, key: usize) -> Option<usize> {
        self.group_by_key.get(&key).copied()
    }

    /// The source keys of a group's members, in declared order.
    pub(crate) fn members(&self, group: usize) -> &[usize] {
        &self.member_keys[self.member_offsets[group]..self.member_offsets[group + 1]]
    }

    /// Offset of a group's first member in the flat member order.
    pub(crate) fn member_offset(&self, group: usize) -> usize {
        self.member_offsets[group]
    }

    /// Total number of grouped elements.
    pub(crate) fn member_count(&self) -> usize {
        self.member_keys.len()
    }
}

/// Where every grouped element sits in the current solution.
///
/// Built once per cursor or phase from a [`ListElementGroups`]; slot `i`
/// holds the `(entity, position)` of the `i`-th member in the groups' flat
/// member order, or `None` while that member is unassigned.
#[derive(Debug, Default)]
pub(crate) struct ListGroupPlacement {
    member_positions: Vec<Option<(usize, usize)>>,
}

impl ListGroupPlacement {
    /// Scans every list once, through `key_at`, to locate each member.
    #[cfg(test)]
    pub(crate) fn locate(
        groups: &ListElementGroups,
        entity_count: usize,
        list_len: impl FnMut(usize) -> usize,
        key_at: impl FnMut(usize, usize) -> Option<usize>,
    ) -> Self {
        Self::scan_locate(groups, entity_count, list_len, key_at, &mut ())
            .expect("uninterrupted scan")
    }
    pub(crate) fn scan_locate(
        groups: &ListElementGroups,
        entity_count: usize,
        mut list_len: impl FnMut(usize) -> usize,
        mut key_at: impl FnMut(usize, usize) -> Option<usize>,
        work: &mut impl Observe,
    ) -> Option<Self> {
        let mut member_positions = vec![None; groups.member_count()];
        for entity in 0..entity_count {
            if work.stopped() {
                return None;
            }
            for position in 0..list_len(entity) {
                if work.stopped() {
                    return None;
                }
                let Some(key) = key_at(entity, position) else {
                    continue;
                };
                let Some(group) = groups.group_of_key(key) else {
                    continue;
                };
                let offset = groups.member_offset(group);
                let mut member = 0;
                for chunk in groups.members(group).chunks(64) {
                    if work.stopped() {
                        return None;
                    }
                    if let Some(i) = chunk.iter().position(|&member| member == key) {
                        member += i;
                        break;
                    }
                    member += chunk.len();
                }
                assert!(
                    member < groups.members(group).len(),
                    "a grouped key is one of its group's members"
                );
                member_positions[offset + member] = Some((entity, position));
            }
        }
        Some(Self { member_positions })
    }

    /// Consume complete groups in declaration order, skipping incomplete ranges.
    pub(crate) fn map_assigned<W: Observe, T>(
        mut self,
        groups: &ListElementGroups,
        work: &mut W,
        mut map: impl FnMut(MemberCoordinates, &mut W) -> Option<T>,
    ) -> Option<Vec<T>> {
        let mut assigned = Vec::new();
        'groups: for range in groups.member_offsets.windows(2) {
            let mut members = MemberCoordinates::new();
            for slot in &mut self.member_positions[range[0]..range[1]] {
                if work.stopped() {
                    return None;
                }
                let Some(position) = slot.take() else {
                    continue 'groups;
                };
                members.push(position);
            }
            assigned.push(map(members, work)?);
        }
        Some(assigned)
    }

    /// The `(entity, position)` of a group's `member`-th member.
    pub(crate) fn member_position(
        &self,
        groups: &ListElementGroups,
        group: usize,
        member: usize,
    ) -> Option<(usize, usize)> {
        self.member_positions[groups.member_offset(group) + member]
    }

    /// Whether every member of a group is assigned.
    #[cfg(test)]
    pub(crate) fn group_is_assigned(&self, groups: &ListElementGroups, group: usize) -> bool {
        let offset = groups.member_offset(group);
        self.member_positions[offset..offset + groups.members(group).len()]
            .iter()
            .all(Option::is_some)
    }
}
