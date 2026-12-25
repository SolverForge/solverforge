# Extending typed relational scoring

[Open the full chapter on solverforge.org](https://solverforge.org/reference/extend-scoring/)

For an executable implementation, start with the [custom constraint test](../crates/solverforge/tests/custom_constraint.rs).

## [Borrowed rows and identities](https://solverforge.org/reference/extend-scoring/#borrowed-rows-and-identities)

## [Compile conditions, then execute their indexes](https://solverforge.org/reference/extend-scoring/#compile-conditions-then-execute-their-indexes)

## [Notifications and terminal scoring](https://solverforge.org/reference/extend-scoring/#notifications-and-terminal-scoring)

Implement `append_penalized_rows` only when a penalty identifies an editable source row. Append indices local to the requested descriptor, never retained storage IDs. When `subset` is supplied, inspect only those rows; a row whose penalty disappeared must contribute nothing. Return the number of source rows inspected. Leave the default for group-only evidence. Use `append_penalized_sequences` for complete sequence groups only. `SequenceMember` carries a descriptor-local row and the original collector point; `group_start` is the group’s offset in the output buffer, never a persistent ID. The director clears the caller’s buffer and removes duplicates in `penalized_rows`; search reads it at committed boundaries.

## [Evaluation ownership](https://solverforge.org/reference/extend-scoring/#evaluation-ownership)

## [Group results and replacement deltas](https://solverforge.org/reference/extend-scoring/#group-results-and-replacement-deltas)

## [Custom `IncrementalConstraint`](https://solverforge.org/reference/extend-scoring/#custom-incrementalconstraint)

## [Verify extensions](https://solverforge.org/reference/extend-scoring/#verify-extensions)
