//! Coordinates live in the draw. Only the opening owns source membership.
use super::{GroupChangeView, GroupSnapshot, GroupSwapView, SwapTable};

#[derive(Clone, Copy)]
pub(crate) enum GroupId {
    Change(usize),
    Swap(usize),
}
pub(crate) enum GroupTable {
    Change(Vec<GroupSnapshot>),
    Swap(SwapTable),
}
pub(crate) enum GroupRef<'a> {
    Change(&'a Vec<GroupSnapshot>),
    Swap(&'a SwapTable),
}
#[derive(Clone, Copy)]
pub(crate) enum GroupView<'a> {
    Change(GroupChangeView<'a>),
    Swap(GroupSwapView<'a>),
}
