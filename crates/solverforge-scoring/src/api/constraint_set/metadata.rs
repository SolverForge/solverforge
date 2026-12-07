//! Per-constraint evaluation results and metadata.

use solverforge_core::ConstraintRef;

/// Result of evaluating a single constraint.
#[derive(Debug, Clone)]
pub struct ConstraintResult<'a, Sc> {
    /// Constraint name.
    pub name: &'a str,
    /// Score contribution from this constraint.
    pub score: Sc,
    /// Number of matches for this constraint.
    pub match_count: usize,
    /// Whether this is a hard constraint.
    pub is_hard: bool,
    /// Bound runtime weight multiplier; `0` means the constraint is disabled.
    pub weight_multiplier: u32,
}

/// Immutable public metadata for a scoring constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstraintMetadata<'a> {
    /// The constraint's package-qualified identity, borrowed from the constraint.
    pub constraint_ref: &'a ConstraintRef,
    /// Whether the constraint is hard.
    pub is_hard: bool,
}

impl<'a> ConstraintMetadata<'a> {
    /// Creates metadata borrowing `constraint_ref`.
    pub fn new(constraint_ref: &'a ConstraintRef, is_hard: bool) -> Self {
        Self {
            constraint_ref,
            is_hard,
        }
    }

    /// Returns the short constraint name.
    pub fn name(&self) -> &str {
        &self.constraint_ref.name
    }

    /// Returns the package-qualified name used for exact matching.
    pub fn full_name(&self) -> String {
        self.constraint_ref.full_name()
    }
}
