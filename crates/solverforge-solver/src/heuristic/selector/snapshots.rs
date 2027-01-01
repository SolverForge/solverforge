//! Immutable selector openings shared by all their draws through step commit.
//! Each writer has exclusive access only to the vacant tail. Published values
//! never move, including inline member arrays in earlier Cartesian rows.

pub(crate) struct SnapshotStore<T> {
    first: Option<Box<Opening<T>>>,
}

struct Opening<T> {
    value: T,
    next: SnapshotStore<T>,
}

impl<T> Default for SnapshotStore<T> {
    fn default() -> Self {
        Self { first: None }
    }
}

impl<T> SnapshotStore<T> {
    fn clear(&mut self) {
        while let Some(mut opening) = self.first.take() {
            self.first = opening.next.first.take();
        }
    }

    pub(crate) fn writer(&mut self) -> SnapshotWriter<'_, T> {
        self.clear();
        SnapshotWriter { tail: Some(self) }
    }
}

impl<T> Drop for SnapshotStore<T> {
    fn drop(&mut self) {
        self.clear();
    }
}

pub(crate) struct SnapshotWriter<'a, T> {
    tail: Option<&'a mut SnapshotStore<T>>,
}

impl<'a, T> SnapshotWriter<'a, T> {
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self { tail: None }
    }

    pub(crate) fn push(&mut self, value: T) -> &'a T {
        let tail = self.tail.take().expect("bound step storage");
        let opening = tail.first.insert(Box::new(Opening {
            value,
            next: SnapshotStore::default(),
        }));
        self.tail = Some(&mut opening.next);
        &opening.value
    }
}

/// Sizing and empty openings keep their table local. The first emitted
/// recipe transfers it to step storage so all draws can borrow its windows.
pub(crate) enum SnapshotTable<'a, T> {
    Local(T),
    Frozen(&'a T),
}

impl<'a, T: Default> SnapshotTable<'a, T> {
    pub(crate) fn table(&self) -> &T {
        match self {
            Self::Local(table) => table,
            Self::Frozen(table) => table,
        }
    }

    pub(crate) fn freeze(&mut self, snapshots: &mut SnapshotWriter<'a, T>) -> &'a T {
        match *self {
            Self::Frozen(table) => table,
            Self::Local(ref mut table) => {
                let frozen = snapshots.push(std::mem::take(table));
                *self = Self::Frozen(frozen);
                frozen
            }
        }
    }
}

#[cfg(test)]
mod tests;
