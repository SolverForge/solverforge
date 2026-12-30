//! A permutation of complete lists, split at new owner boundaries.
use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::{ListMoveAccess, ListRuinAccess};
use crate::heuristic::r#move::metadata::{encode_usize, hash_str, MoveIdentity, MoveTabuScope};
use crate::heuristic::r#move::MoveTabuSignature;
use crate::stats::CandidateTraceIdentity;

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Repartition {
    pub(crate) owners: SmallVec<[usize; 12]>,
    /// Cumulative ends in ascending owner order, including empty lists.
    pub(crate) before: SmallVec<[u8; 12]>,
    pub(crate) after: SmallVec<[u8; 12]>,
    /// Original flattened offset at each destination offset.
    pub(crate) order: SmallVec<[u8; 64]>,
}

fn ranges(ends: &[u8]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut start = 0;
    ends.iter().map(move |&end| {
        let range = start..usize::from(end);
        start = range.end;
        range
    })
}

impl Repartition {
    fn shape_valid(&self) -> bool {
        let n = self.order.len();
        if !(2..=12).contains(&self.owners.len())
            || !(1..=64).contains(&n)
            || self.owners.windows(2).any(|pair| pair[0] >= pair[1])
            || [&self.before, &self.after].iter().any(|ends| {
                ends.len() != self.owners.len()
                    || !ends.is_sorted()
                    || ends.last() != Some(&(n as u8))
            })
        {
            return false;
        }
        let mut seen = 0u64;
        self.order.iter().all(|&source| {
            if usize::from(source) >= n || seen & (1u64 << source) != 0 {
                return false;
            }
            seen |= 1u64 << source;
            true
        })
    }

    pub(crate) fn reversed(&self) -> bool {
        self.before == self.after
            && ranges(&self.before).all(|row| {
                row.len() >= 2
                    && self.order[row.start..row.end]
                        .iter()
                        .copied()
                        .map(usize::from)
                        .eq(row.rev())
            })
    }

    fn components<'a>(
        &'a self,
        before: &'a [u8],
        after: &'a [u8],
        order: &'a [u8],
    ) -> impl Iterator<Item = usize> + 'a {
        std::iter::once(self.owners.len())
            .chain(self.owners.iter().copied())
            .chain(
                before
                    .iter()
                    .chain(after)
                    .chain(order)
                    .copied()
                    .map(usize::from),
            )
    }
}

pub(crate) fn repartition_is_doable<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    plan: &Repartition,
    director: &D,
) -> bool {
    if !plan.shape_valid() {
        return false;
    }
    let solution = director.working_solution();
    let count = access.entity_count(solution);
    for ((&owner, old), new) in plan
        .owners
        .iter()
        .zip(ranges(&plan.before))
        .zip(ranges(&plan.after))
    {
        if owner >= count
            || access.list_len(solution, owner) != old.len()
            || crate::pinning::entity_is_pinned(director, access.descriptor_index(), owner)
            || plan.order[new].iter().copied().map(usize::from).eq(old)
        {
            return false;
        }
    }
    if !access.has_owner_binding() {
        return true;
    }
    let mut destinations = [0; 64];
    for (&owner, row) in plan.owners.iter().zip(ranges(&plan.after)) {
        for &offset in &plan.order[row] {
            destinations[usize::from(offset)] = owner;
        }
    }
    for (&owner, row) in plan.owners.iter().zip(ranges(&plan.before)) {
        for (pos, offset) in row.enumerate() {
            let Some(value) = access.list_get(solution, owner, pos) else {
                return false;
            };
            if !access
                .owner_restriction(solution, count, &value)
                .allows(destinations[offset])
            {
                return false;
            }
        }
    }
    true
}

pub(crate) fn repartition_apply<S: PlanningSolution, A: ListRuinAccess<S>, D: Director<S>>(
    access: &A,
    plan: &Repartition,
    director: &mut D,
    undo: bool,
) {
    let descriptor = access.descriptor_index();
    let (from, to) = if undo {
        (&plan.after, &plan.before)
    } else {
        (&plan.before, &plan.after)
    };
    // Scratch is always indexed by original offset: gather on apply, scatter on undo.
    let mut values: [Option<A::Element>; 64] = [const { None }; 64];
    for &owner in &plan.owners {
        director.before_variable_changed(descriptor, owner);
    }
    let solution = director.working_solution_mut();
    for (&owner, row) in plan.owners.iter().zip(ranges(from)) {
        for (pos, offset) in row.enumerate().rev() {
            let index = if undo {
                usize::from(plan.order[offset])
            } else {
                offset
            };
            values[index] = Some(access.list_remove(solution, owner, pos));
        }
    }
    for (&owner, row) in plan.owners.iter().zip(ranges(to)) {
        for (pos, offset) in row.enumerate() {
            let index = if undo {
                offset
            } else {
                usize::from(plan.order[offset])
            };
            access.list_insert(
                solution,
                owner,
                pos,
                values[index].take().expect("validated permutation"),
            );
        }
    }
    for &owner in &plan.owners {
        director.after_variable_changed(descriptor, owner);
    }
}

pub(crate) fn repartition_tabu_signature<
    S: PlanningSolution,
    A: ListMoveAccess<S>,
    D: Director<S>,
>(
    access: &A,
    plan: &Repartition,
    director: &D,
) -> MoveTabuSignature {
    let solution = director.working_solution();
    let scope = MoveTabuScope::new(access.descriptor_index(), access.variable_name());
    let mut inverse = [0; 64];
    for (dest, &source) in plan.order.iter().enumerate() {
        inverse[usize::from(source)] = dest as u8;
    }
    let identity = |before: &[u8], after: &[u8], order: &[u8]| {
        let mut id = MoveIdentity::with_capacity(4 + 3 * plan.owners.len() + 2 * order.len());
        id.extend(
            [
                hash_str("list_repartition"),
                encode_usize(access.descriptor_index()),
                hash_str(access.variable_name()),
            ]
            .into_iter()
            .chain(plan.components(before, after, order).map(encode_usize)),
        );
        id
    };
    let n = plan.order.len();
    let mut forward = identity(&plan.before, &plan.after, &plan.order);
    let values_start = forward.len();
    for (&owner, row) in plan.owners.iter().zip(ranges(&plan.before)) {
        for pos in 0..row.len() {
            forward.push(
                access.tabu_value_id(solution, access.list_get(solution, owner, pos).as_ref()),
            );
        }
    }
    let ids = &forward[values_start..];
    let mut reverse = identity(&plan.after, &plan.before, &inverse[..n]);
    reverse.extend(plan.order.iter().map(|&i| ids[usize::from(i)]));
    let mut signature = MoveTabuSignature::from_identity(scope, forward, reverse)
        .with_entity_tokens(
            plan.owners
                .iter()
                .map(|&owner| scope.entity_token(encode_usize(owner))),
        );
    signature.destination_value_tokens.extend(
        signature.move_id[values_start..]
            .iter()
            .map(|&id| scope.value_token(id)),
    );
    signature
}

pub(crate) fn repartition_candidate_trace_identity<S, A: ListMoveAccess<S>>(
    access: &A,
    plan: &Repartition,
) -> CandidateTraceIdentity {
    CandidateTraceIdentity::logical_move(
        access.descriptor_index(),
        access.variable_name(),
        "list_repartition",
        plan.components(&plan.before, &plan.after, &plan.order),
    )
}
