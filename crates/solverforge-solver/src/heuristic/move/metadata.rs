use std::collections::hash_map::DefaultHasher;
use std::fmt::{Debug, Write};
use std::hash::Hasher;

use smallvec::{smallvec, SmallVec};

pub(crate) const NONE_ID: u64 = u64::MAX;
/// Canonical tag for a dynamic list element's declared source key.
///
/// Runtime list moves must never hash the debug wrapper (`Dynamic(…)`): it is
/// an implementation detail and would make an otherwise identical dynamic
/// declaration use a different tabu identity from its source stream. The
/// move scope already carries the descriptor and variable identity, so this
/// tag only distinguishes the dynamic source-key representation inside that
/// declared slot.
pub(crate) const TABU_VALUE_RUNTIME_DYNAMIC_LIST_SOURCE: u64 = 0xD1A5_7EED_0000_0001;
pub(crate) type MoveIdentity = SmallVec<[u64; 8]>;

/// The variable a tabu token or signature belongs to: an entity descriptor
/// and one of its variables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MoveTabuScope {
    /// Entity descriptor index of the move's variable.
    pub descriptor_index: usize,
    /// Name of the move's variable.
    pub variable_name: &'static str,
}

impl MoveTabuScope {
    /// Builds a scope for a variable.
    pub const fn new(descriptor_index: usize, variable_name: &'static str) -> Self {
        Self {
            descriptor_index,
            variable_name,
        }
    }

    /// Builds an entity tabu token in this scope.
    pub const fn entity_token(self, entity_id: u64) -> ScopedEntityTabuToken {
        ScopedEntityTabuToken {
            scope: self,
            entity_id,
        }
    }

    /// Builds a value tabu token in this scope.
    pub const fn value_token(self, value_id: u64) -> ScopedValueTabuToken {
        ScopedValueTabuToken {
            scope: self,
            value_id,
        }
    }
}

/// An entity identity scoped to a variable, used by entity tabu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScopedEntityTabuToken {
    /// The variable scope.
    pub scope: MoveTabuScope,
    /// Identity of the entity.
    pub entity_id: u64,
}

/// A value identity scoped to a variable, used by value tabu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScopedValueTabuToken {
    /// The variable scope.
    pub scope: MoveTabuScope,
    /// Identity of the destination value.
    pub value_id: u64,
}

/// The undo identity of a move: either the move identity itself (the move
/// undoes to the same id it carries) or an explicit distinct reverse id.
///
/// Self-undoing moves store one identity instead of two equal ones; the
/// reverse view resolves to the stored move id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MoveUndoIdentity {
    SameAsMoveId,
    Explicit(MoveIdentity),
}

/// Tabu identity of one move: its scope, the entity and destination-value
/// tokens it touches, its exact move id and its reverse (undo) id.
///
/// Constructors copy the given ids into inline storage; ids of up to eight
/// components and up to two tokens of each kind stay off the heap.
///
/// The canonical local-search path uses this structure to drive all tabu
/// dimensions from one source of truth:
/// - `entity_tokens` for entity tabu
/// - `destination_value_tokens` for value tabu
/// - `move_id` for exact move tabu
/// - `undo_move_id` for reverse-move tabu
///
/// Exact-move identities intentionally stay as ordered raw components rather
/// than pre-hashed scalars so exact and reverse memories retain their original
/// structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveTabuSignature {
    pub(crate) scope: MoveTabuScope,
    pub(crate) entity_tokens: SmallVec<[ScopedEntityTabuToken; 2]>,
    pub(crate) destination_value_tokens: SmallVec<[ScopedValueTabuToken; 2]>,
    pub(crate) move_id: MoveIdentity,
    pub(crate) undo_move_id: MoveUndoIdentity,
}

impl MoveTabuSignature {
    /// A move whose undo identity equals its move identity.
    pub fn new_self_undoing(scope: MoveTabuScope, move_id: &[u64]) -> Self {
        Self::from_self_undoing_identity(scope, MoveIdentity::from_slice(move_id))
    }

    /// A move whose reverse identity is spelled out (distinct undo id).
    pub fn new(scope: MoveTabuScope, move_id: &[u64], undo_move_id: &[u64]) -> Self {
        Self::from_identity(
            scope,
            MoveIdentity::from_slice(move_id),
            MoveIdentity::from_slice(undo_move_id),
        )
    }

    /// Takes ownership of an already built self-undoing move identity.
    pub(crate) fn from_self_undoing_identity(scope: MoveTabuScope, move_id: MoveIdentity) -> Self {
        Self {
            scope,
            entity_tokens: SmallVec::new(),
            destination_value_tokens: SmallVec::new(),
            move_id,
            undo_move_id: MoveUndoIdentity::SameAsMoveId,
        }
    }

    /// Takes ownership of already built move and undo identities.
    pub(crate) fn from_identity(
        scope: MoveTabuScope,
        move_id: MoveIdentity,
        undo_move_id: MoveIdentity,
    ) -> Self {
        Self {
            scope,
            entity_tokens: SmallVec::new(),
            destination_value_tokens: SmallVec::new(),
            move_id,
            undo_move_id: MoveUndoIdentity::Explicit(undo_move_id),
        }
    }

    /// The scope the move's tokens and ids belong to.
    pub fn scope(&self) -> MoveTabuScope {
        self.scope
    }

    /// The entity tokens entity tabu records for this move.
    pub fn entity_tokens(&self) -> &[ScopedEntityTabuToken] {
        &self.entity_tokens
    }

    /// The destination value tokens value tabu records for this move.
    pub fn destination_value_tokens(&self) -> &[ScopedValueTabuToken] {
        &self.destination_value_tokens
    }

    /// The exact move identity move tabu records for this move.
    pub fn move_id(&self) -> &[u64] {
        &self.move_id
    }

    /// The reverse identity this move records when it is accepted.
    pub fn undo_id(&self) -> &[u64] {
        match &self.undo_move_id {
            MoveUndoIdentity::SameAsMoveId => &self.move_id,
            MoveUndoIdentity::Explicit(id) => id,
        }
    }

    pub(crate) fn with_entity_buffer(
        mut self,
        tokens: SmallVec<[ScopedEntityTabuToken; 2]>,
    ) -> Self {
        self.entity_tokens = tokens;
        self
    }

    pub(crate) fn with_value_buffer(mut self, tokens: SmallVec<[ScopedValueTabuToken; 2]>) -> Self {
        self.destination_value_tokens = tokens;
        self
    }

    /// Replaces the entity tokens.
    pub fn with_entity_tokens<I>(mut self, entity_tokens: I) -> Self
    where
        I: IntoIterator<Item = ScopedEntityTabuToken>,
    {
        self.entity_tokens = entity_tokens.into_iter().collect();
        self
    }

    /// Replaces the destination value tokens.
    pub fn with_destination_value_tokens<I>(mut self, destination_value_tokens: I) -> Self
    where
        I: IntoIterator<Item = ScopedValueTabuToken>,
    {
        self.destination_value_tokens = destination_value_tokens.into_iter().collect();
        self
    }
}

pub(crate) fn encode_usize(value: usize) -> u64 {
    value as u64
}

pub(crate) fn encode_option_usize(value: Option<usize>) -> u64 {
    value.map_or(NONE_ID, encode_usize)
}

/// Encodes a dynamic list element by its canonical declared source key.
///
/// XOR is intentionally a bijection over `u64`: distinct source keys stay
/// distinct without allocating or depending on `Debug` formatting.
pub(crate) const fn encode_runtime_dynamic_list_source(source_key: usize) -> u64 {
    TABU_VALUE_RUNTIME_DYNAMIC_LIST_SOURCE ^ source_key as u64
}

pub(crate) fn hash_str(value: &str) -> u64 {
    // FNV-1a over the UTF-8 bytes: allocation-free and SipHash-free, so the
    // immutable static variable-name prefix of a tabu identity composes
    // without a `DefaultHasher` per pull. Opaque token values only ever
    // compare against tokens produced by this same function.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

struct DebugHashWriter(DefaultHasher);

impl Write for DebugHashWriter {
    fn write_str(&mut self, value: &str) -> std::fmt::Result {
        self.0.write(value.as_bytes());
        Ok(())
    }
}

pub(crate) fn hash_debug<T: Debug>(value: &T) -> u64 {
    let mut writer = DebugHashWriter(DefaultHasher::new());
    write!(&mut writer, "{value:?}").expect("writing to the hasher cannot fail");
    // Match str::hash's prefix-free terminator after the entire Debug output.
    writer.0.write_u8(0xff);
    writer.0.finish()
}

pub(crate) fn encode_option_debug<T: Debug>(value: Option<&T>) -> u64 {
    value.map_or(NONE_ID, hash_debug)
}

pub(crate) const TABU_OP_SWAP: u64 = 0xF000_0000_0000_0001;
pub(crate) const TABU_OP_PILLAR_SWAP: u64 = 0xF000_0000_0000_0002;
pub(crate) const TABU_OP_LIST_SWAP: u64 = 0xF000_0000_0000_0003;
pub(crate) const TABU_OP_LIST_REVERSE: u64 = 0xF000_0000_0000_0004;
pub(crate) const TABU_OP_LIST_PERMUTE: u64 = 0xF000_0000_0000_0005;
pub(crate) const TABU_OP_LIST_MULTI_SWAP: u64 = 0xF000_0000_0000_0006;

pub(crate) fn scoped_move_identity(
    scope: MoveTabuScope,
    operation_id: u64,
    components: impl IntoIterator<Item = u64>,
) -> MoveIdentity {
    let mut identity = smallvec![
        operation_id,
        encode_usize(scope.descriptor_index),
        hash_str(scope.variable_name),
    ];
    identity.extend(components);
    identity
}

pub(crate) fn ordered_coordinate_pair(first: (u64, u64), second: (u64, u64)) -> [(u64, u64); 2] {
    if first <= second {
        [first, second]
    } else {
        [second, first]
    }
}

pub(crate) fn append_canonical_usize_slice_pair(
    identity: &mut MoveIdentity,
    left: &[usize],
    right: &[usize],
) {
    let (first, second) = if left <= right {
        (left, right)
    } else {
        (right, left)
    };
    identity.push(encode_usize(first.len()));
    identity.push(encode_usize(second.len()));
    identity.extend(first.iter().map(|&idx| encode_usize(idx)));
    identity.push(NONE_ID);
    identity.extend(second.iter().map(|&idx| encode_usize(idx)));
}

fn append_unique_tokens<T>(target: &mut SmallVec<[T; 2]>, tokens: &[T])
where
    T: Copy + PartialEq,
{
    for &token in tokens {
        if !target.contains(&token) {
            target.push(token);
        }
    }
}

pub(crate) fn compose_sequential_tabu_signature(
    prefix: &'static str,
    left: &MoveTabuSignature,
    right: &MoveTabuSignature,
) -> MoveTabuSignature {
    // The pair owns its tokens while `left` stays live: Cartesian cursors
    // compose the same left signature again with the next right sibling.
    let mut entity_tokens = left.entity_tokens.clone();
    append_unique_tokens(&mut entity_tokens, &right.entity_tokens);

    let mut destination_value_tokens = left.destination_value_tokens.clone();
    append_unique_tokens(
        &mut destination_value_tokens,
        &right.destination_value_tokens,
    );

    let mut move_id = smallvec![hash_str(prefix)];
    move_id.extend(left.move_id.iter().copied());
    move_id.extend(right.move_id.iter().copied());

    let mut undo_move_id = smallvec![hash_str(prefix)];
    undo_move_id.extend(right.undo_id().iter().copied());
    undo_move_id.extend(left.undo_id().iter().copied());

    let scope = if left.scope == right.scope {
        left.scope
    } else {
        MoveTabuScope::new(left.scope.descriptor_index, prefix)
    };

    MoveTabuSignature {
        scope,
        entity_tokens,
        destination_value_tokens,
        move_id,
        undo_move_id: MoveUndoIdentity::Explicit(undo_move_id),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    use super::{
        compose_sequential_tabu_signature, hash_debug, hash_str, MoveTabuScope, MoveTabuSignature,
    };

    fn allocated_hash_debug<T: std::fmt::Debug>(value: &T) -> u64 {
        let mut hasher = DefaultHasher::new();
        format!("{value:?}").hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn streamed_debug_hash_matches_allocating_identity() {
        let fragmented = ["αβγ", "a long string crossing several hash blocks", "🦀"];
        assert_eq!(hash_debug(&fragmented), allocated_hash_debug(&fragmented));
        assert_eq!(hash_debug(&42_usize), allocated_hash_debug(&42_usize));
        assert_eq!(
            hash_debug(&("a\nlonger value", vec![1_u8, 2, 3])),
            allocated_hash_debug(&("a\nlonger value", vec![1_u8, 2, 3]))
        );
    }

    #[test]
    fn signature_retains_spilled_token_storage() {
        let scope = MoveTabuScope::new(0, "route");
        let entities = (0..12)
            .map(|id| scope.entity_token(id))
            .collect::<smallvec::SmallVec<[_; 2]>>();
        let values = (0..12)
            .map(|id| scope.value_token(id))
            .collect::<smallvec::SmallVec<[_; 2]>>();
        let origins = (entities.as_ptr(), values.as_ptr());
        let signature = MoveTabuSignature::new_self_undoing(scope, &[1])
            .with_entity_buffer(entities)
            .with_value_buffer(values);
        assert_eq!(signature.entity_tokens().as_ptr(), origins.0);
        assert_eq!(signature.destination_value_tokens().as_ptr(), origins.1);
    }

    #[test]
    fn nested_pairs_keep_composed_and_undo_identities() {
        const PREFIX: &str = "cartesian_product";
        let tag = hash_str(PREFIX);
        let row = MoveTabuScope::new(0, "row");
        let col = MoveTabuScope::new(1, "col");
        let a = MoveTabuSignature::new(row, &[1, 2], &[3, 4])
            .with_entity_tokens([1, 1, 2].map(|id| row.entity_token(id)))
            .with_destination_value_tokens([row.value_token(10)]);
        let b = MoveTabuSignature::new_self_undoing(row, &[5, 6])
            .with_entity_tokens([2, 3].map(|id| row.entity_token(id)))
            .with_destination_value_tokens([10, 11].map(|id| row.value_token(id)));
        let c = MoveTabuSignature::new(col, &[7], &[8])
            .with_entity_tokens([col.entity_token(1)])
            .with_destination_value_tokens([col.value_token(10)]);
        let sibling = MoveTabuSignature::new(col, &[9], &[12]);

        let ab = compose_sequential_tabu_signature(PREFIX, &a, &b);
        assert_eq!(ab.scope(), row);
        assert_eq!(ab.move_id(), &[tag, 1, 2, 5, 6]);
        assert_eq!(ab.undo_id(), &[tag, 5, 6, 3, 4]);

        let bc = compose_sequential_tabu_signature(PREFIX, &b, &c);
        let left_nested = compose_sequential_tabu_signature(PREFIX, &ab, &c);
        let right_nested = compose_sequential_tabu_signature(PREFIX, &a, &bc);
        assert_eq!(left_nested.move_id(), &[tag, tag, 1, 2, 5, 6, 7]);
        assert_eq!(left_nested.undo_id(), &[tag, 8, tag, 5, 6, 3, 4]);
        assert_eq!(right_nested.move_id(), &[tag, 1, 2, tag, 5, 6, 7]);
        assert_eq!(right_nested.undo_id(), &[tag, tag, 8, 5, 6, 3, 4]);

        // Duplicates within the left leg stay; the right leg adds only tokens
        // not seen yet, and equal ids in another scope are distinct.
        for nested in [&left_nested, &right_nested] {
            assert_eq!(nested.scope(), MoveTabuScope::new(0, PREFIX));
            assert_eq!(
                nested.entity_tokens(),
                &[
                    row.entity_token(1),
                    row.entity_token(1),
                    row.entity_token(2),
                    row.entity_token(3),
                    col.entity_token(1),
                ]
            );
            assert_eq!(
                nested.destination_value_tokens(),
                &[
                    row.value_token(10),
                    row.value_token(11),
                    col.value_token(10),
                ]
            );
        }

        // The left signature is reused for the next right sibling.
        let next = compose_sequential_tabu_signature(PREFIX, &ab, &sibling);
        assert_eq!(next.move_id(), &[tag, tag, 1, 2, 5, 6, 9]);
        assert_eq!(next.undo_id(), &[tag, 12, tag, 5, 6, 3, 4]);
        assert_eq!(next.entity_tokens(), ab.entity_tokens());
        assert_eq!(
            next.destination_value_tokens(),
            ab.destination_value_tokens()
        );
    }
}
