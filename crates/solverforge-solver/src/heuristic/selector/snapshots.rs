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

    pub(crate) fn reborrow(&mut self) -> SnapshotWriter<'_, T> {
        self.tail
            .as_deref_mut()
            .expect("bound step storage")
            .writer()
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

#[cfg(test)]
mod tests;
