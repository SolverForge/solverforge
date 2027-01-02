//! Element groups of list variables: members that share one owner and move
//! together, placed jointly by group moves, ruin and recreate, and scored
//! list construction.

mod index;
mod joint;
mod regret;
pub(crate) use regret::RegretValue;

#[cfg(test)]
mod tests;

pub(crate) use index::{ListElementGroups, ListGroupPlacement};
pub(crate) use joint::JointPlacements;
pub(crate) use joint::{
    member_gap, JointBounds, JointChoice, JointPositions, JointSearch, Placement,
    DEFAULT_GROUP_MEMBER_DISTANCE, DEFAULT_GROUP_OWNERS,
};
#[cfg(test)]
pub(crate) use joint::{search_eligible_placement, search_joint_placement};
