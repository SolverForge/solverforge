//! Immutable selector openings shared by all their draws through step commit.
//! Each writer has exclusive access only to the vacant tail. Published values
//! never move, including inline member arrays in earlier Cartesian rows.

use crate::builder::selector::types::OpeningPool;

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
        SnapshotWriter {
            tail: Some(self),
            pool: None,
            flat: None,
        }
    }
}

impl<T> Drop for SnapshotStore<T> {
    fn drop(&mut self) {
        self.clear();
    }
}

pub(crate) struct SnapshotWriter<'a, T> {
    tail: Option<&'a mut SnapshotStore<T>>,
    pool: Option<Box<OpeningPool<T>>>,
    flat: Option<usize>,
}

impl<'a, T> SnapshotWriter<'a, T> {
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self {
            tail: None,
            pool: None,
            flat: None,
        }
    }

    // A flat owns the pool only for the duration of a pull. No references
    // into it escape generation: retained coordinates carry slot IDs.
    pub(crate) fn exchange(&mut self, pool: &mut Option<Box<OpeningPool<T>>>, flat: Option<usize>) {
        std::mem::swap(pool, &mut self.pool);
        self.flat = flat;
    }

    pub(crate) fn get(&self, id: usize) -> &T {
        self.pool
            .as_ref()
            .and_then(|pool| pool.get(id))
            .expect("live cursor opening")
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
    Indexed(usize),
}

impl<'a, T: Default> SnapshotTable<'a, T> {
    pub(crate) fn table(&self) -> &T {
        match self {
            Self::Local(table) => table,
            Self::Frozen(table) => table,
            Self::Indexed(_) => unreachable!("indexed opening requires a cursor pool"),
        }
    }

    pub(crate) fn table_with<'v>(&'v self, writer: &'v SnapshotWriter<'a, T>) -> &'v T {
        match self {
            Self::Indexed(id) => writer.get(*id),
            _ => self.table(),
        }
    }

    pub(crate) fn publish(&mut self, writer: &mut SnapshotWriter<'a, T>) -> Result<&'a T, usize> {
        if let Self::Indexed(id) = self {
            return Err(*id);
        }
        if let (Self::Local(value), Some(flat)) = (&mut *self, writer.flat) {
            let pool = writer
                .pool
                .get_or_insert_with(|| Box::new(OpeningPool::new()));
            let id = pool.open(std::mem::take(value), flat);
            *self = Self::Indexed(id);
            return Err(id);
        }
        Ok(self.freeze(writer))
    }

    pub(crate) fn freeze(&mut self, snapshots: &mut SnapshotWriter<'a, T>) -> &'a T {
        match *self {
            Self::Frozen(table) => table,
            Self::Indexed(_) => unreachable!("cannot extend the lifetime of a cursor opening"),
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
