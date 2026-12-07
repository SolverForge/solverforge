//! How a constraint's score couples list edits to different entities.

/// Reads entity `entity`'s planning list (the `Vec<usize>` of element indexes
/// it owns) from the solution.
pub type ListField<S> = for<'a> fn(&'a S, usize) -> &'a [usize];

/// How the score change of a list edit to one entity of an entity class
/// depends on edits to other entities of that class.
///
/// A constraint answers for its own structure: a row read from one entity
/// depends only on that entity's state, because incremental scoring
/// re-scores a row only when its own entity changes. Variants are ordered
/// from least to most coupled, and a constraint set is as coupled as its
/// most coupled constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EditCoupling {
    /// List edits of the class never change this constraint's rows.
    Unaffected,
    /// Each row is read from one entity: an edit adds the same score change
    /// whatever was edited on other entities.
    Independent,
    /// [`Independent`](Self::Independent), plus a term set only by which
    /// element values the class's lists hold: inserting a value changes it
    /// by the same amount whichever entity holds the value and wherever.
    HeldValues,
    /// Edits to different entities may interact.
    Coupled,
}

impl EditCoupling {
    /// The coupling of two constraints scored together: the more coupled one.
    #[inline]
    pub fn and(self, other: Self) -> Self {
        self.max(other)
    }
}
