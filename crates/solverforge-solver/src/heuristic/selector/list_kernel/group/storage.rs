//! Publication storage for group changes and swaps.

use crate::builder::selector::types::OpeningPool;
use crate::heuristic::selector::snapshots::{SnapshotStore, SnapshotWriter};

use super::{GroupSnapshot, SwapTable};
use crate::heuristic::r#move::list_kernel::{GroupId, GroupRef, GroupTable};

/// Per-step storage for group openings that emitted at least one move.
#[derive(Default)]
pub(crate) struct GroupStores {
    changes: SnapshotStore<Vec<GroupSnapshot>>,
    swaps: SnapshotStore<SwapTable>,
}

impl GroupStores {
    pub(crate) fn writer(&mut self) -> GroupWriters<'_> {
        GroupWriters {
            changes: self.changes.writer(),
            swaps: self.swaps.writer(),
        }
    }
}

/// Publication tails shared by group cursors in the current step.
pub(crate) struct GroupWriters<'a> {
    pub(super) changes: SnapshotWriter<'a, Vec<GroupSnapshot>>,
    pub(super) swaps: SnapshotWriter<'a, SwapTable>,
}

/// Cursor-owned tables shared by indexed group draws.
#[derive(Default)]
pub(crate) struct GroupPools {
    pub(crate) changes: Option<Box<OpeningPool<Vec<GroupSnapshot>>>>,
    pub(crate) swaps: Option<Box<OpeningPool<SwapTable>>>,
}

impl GroupWriters<'_> {
    pub(crate) fn get(&self, id: GroupId) -> GroupRef<'_> {
        match id {
            GroupId::Change(i) => GroupRef::Change(self.changes.get(i)),
            GroupId::Swap(i) => GroupRef::Swap(self.swaps.get(i)),
        }
    }

    pub(crate) fn exchange(&mut self, pools: &mut GroupPools, flat: Option<usize>) {
        self.changes.exchange(&mut pools.changes, flat);
        self.swaps.exchange(&mut pools.swaps, flat);
    }

    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self {
            changes: SnapshotWriter::empty(),
            swaps: SnapshotWriter::empty(),
        }
    }
}
impl GroupPools {
    pub(crate) fn get(&self, id: GroupId) -> Option<GroupRef<'_>> {
        Some(match id {
            GroupId::Change(i) => GroupRef::Change(self.changes.as_ref()?.get(i)?),
            GroupId::Swap(i) => GroupRef::Swap(self.swaps.as_ref()?.get(i)?),
        })
    }
    pub(crate) fn share(&mut self, id: GroupId) {
        match id {
            GroupId::Change(i) => self.changes.as_mut().unwrap().share(i),
            GroupId::Swap(i) => self.swaps.as_mut().unwrap().share(i),
        }
    }
    pub(crate) fn close(&mut self, flat: usize) {
        if let Some(pool) = &mut self.changes {
            pool.close(flat);
        }
        if let Some(pool) = &mut self.swaps {
            pool.close(flat);
        }
    }
    pub(crate) fn release(&mut self, id: GroupId) {
        match id {
            GroupId::Change(i) => self.changes.as_mut().unwrap().release(i),
            GroupId::Swap(i) => self.swaps.as_mut().unwrap().release(i),
        }
    }
    pub(crate) fn take(&mut self, id: GroupId) -> GroupTable {
        match id {
            GroupId::Change(i) => GroupTable::Change(self.changes.as_mut().unwrap().take(i)),
            GroupId::Swap(i) => GroupTable::Swap(self.swaps.as_mut().unwrap().take(i)),
        }
    }
}
