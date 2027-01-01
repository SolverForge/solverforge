//! Greedy recreate of ruined elements. Graph scans borrow the repair control.
//!
//! Each round places the remaining element whose best insertion scores
//! highest, at that insertion; ties go to the first element, then the first
//! owner, then the first position. When the score director reports that list
//! edits to different entities score independently
//! ([`EditCoupling::Independent`]) and no precedence graph applies, an
//! insertion's score change depends only on its destination list, so a round
//! keeps each element's best from the previous round and re-trials only the
//! list the previous placement changed. Under [`EditCoupling::HeldValues`] a
//! placement may also shift every insertion of another element by one amount,
//! so the round re-scores that element's kept best once to pick up the shift.
//! Every path places the same elements at the same positions.
//!
//! A ruin emitted with [`RecreateDestinations`] listing nearby owners trials
//! only those owners and the first eligible empty owner; with
//! [`RecreateDestinations::ALL`] it trials every owner.
//!
//! With R removals from N assigned elements and D destinations (all owners
//! or at most eight nearby plus one empty), round j, starting at zero, has
//! R-j elements and at most N-R+j+D insertion positions per element. A held
//! best rescore replaces a scan of its unchanged owner, never adding to this
//! bound. Each position costs at most one trial edit and score. Add R removals
//! and at most R winning edits, plus at most R cached base scores. Precedence
//! rejections spend neither counter, so poll even on those positions.

mod sweep;
#[cfg(test)]
mod tests;

use crate::list_groups::RegretValue;
use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::{Director, EditCoupling};

use crate::heuristic::selector::precedence_route::{node_index, RecreateGraph};

use super::budget::RepairScan;
use super::recreate_destinations::{RecreateDestinations, RECREATE_NEARBY_OWNERS};
use super::ruin::{restore_remaining_elements, RuinUndo};
use super::ListRuinAccess;

/// Removed elements awaiting placement: original order index, source entity,
/// original position, and the element while it is unplaced.
pub(super) type Remaining<E> = SmallVec<[(usize, usize, usize, Option<E>); 8]>;

/// Keep each score with the round it came from. Its gain can exceed i64
/// even when both endpoint scores are representable.
type Best<Sc> = Option<(usize, usize, RegretValue<Sc>)>;

pub(super) fn recreate<S, A, D, const NATIVE: bool>(
    access: &A,
    remaining: &mut Remaining<A::Element>,
    skip_empty_destinations: bool,
    destinations: &RecreateDestinations,
    score_director: &mut D,
    control: &mut impl super::Control,
) -> RuinUndo
where
    S: PlanningSolution,
    A: super::TrialAdvance<S, NATIVE>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    let entity_count = access.entity_count(score_director.working_solution());
    let mut placements = RuinUndo::new();
    if !control.poll() {
        restore_remaining_elements(access, &placements, remaining, score_director);
        return placements;
    }
    let Ok(mut precedence_graph) = access
        .recreate_precedence_graph(score_director.working_solution(), &mut RepairScan(control))
    else {
        restore_remaining_elements(access, &placements, remaining, score_director);
        return placements;
    };
    let coupling = access.list_field().map_or(EditCoupling::Coupled, |list| {
        score_director.edit_coupling(descriptor_index, list)
    });
    let cached = coupling < EditCoupling::Coupled && precedence_graph.is_none();
    let shifts = coupling == EditCoupling::HeldValues;
    // Owner-local scores can still distinguish identical lists on different
    // owners. Only prune when the score is unaffected and no graph applies.
    let interchangeable_empty = coupling == EditCoupling::Unaffected && cached;
    let nearby = nearby_owners(access, destinations, entity_count, score_director, control);
    let mut bests: SmallVec<[Best<S::Score>; 8]> = SmallVec::from_elem(None, remaining.len());
    // The owner the previous placement changed; `None` re-trials every owner.
    let mut changed: Option<usize> = None;

    'repair: while placements.len() < remaining.len() {
        if !placements.is_empty() && !cached {
            if !control.poll() {
                break;
            }
            // The previous placement invalidated the old graph. Release its
            // storage before constructing the replacement.
            drop(precedence_graph.take());
            let Ok(graph) = access.recreate_precedence_graph(
                score_director.working_solution(),
                &mut RepairScan(control),
            ) else {
                restore_remaining_elements(access, &placements, remaining, score_director);
                return RuinUndo::new();
            };
            precedence_graph = graph;
        }
        if cached && !control.score() {
            break;
        }
        let base = cached.then(|| score_director.calculate_score());
        for remaining_index in 0..remaining.len() {
            if !control.poll() {
                break 'repair;
            }
            let Some(mut element) = remaining[remaining_index].3.take() else {
                continue;
            };
            let restriction =
                access.owner_restriction(score_director.working_solution(), entity_count, &element);
            let allowed = |destination: usize, director: &D| {
                restriction.allows(destination)
                    && !crate::pinning::entity_is_pinned(director, descriptor_index, destination)
            };
            match (changed, bests[remaining_index]) {
                (Some(changed), Some((best_entity, best_position, mut best_value)))
                    if best_entity != changed && allowed(best_entity, score_director) =>
                {
                    if let (true, Some(base)) = (shifts, base) {
                        let score;
                        (element, score) = score_at(
                            access,
                            score_director,
                            best_entity,
                            best_position,
                            element,
                            control,
                        );
                        let Some(score) = score else {
                            remaining[remaining_index].3 = Some(element);
                            break 'repair;
                        };
                        best_value = RegretValue::new(score, Some(base));
                        bests[remaining_index] = Some((best_entity, best_position, best_value));
                    }
                    if allowed(changed, score_director) {
                        let destination_len =
                            access.list_len(score_director.working_solution(), changed);
                        let trial;
                        (element, trial) = best_on_entity(
                            access,
                            score_director,
                            &mut precedence_graph,
                            skip_empty_destinations,
                            changed,
                            destination_len,
                            element,
                            control,
                        );
                        if let (Some((position, score)), Some(base)) = (trial, base) {
                            let value = RegretValue::new(score, Some(base));
                            let order = value.compare(best_value);
                            if order.is_gt() || (order.is_eq() && changed < best_entity) {
                                bests[remaining_index] = Some((changed, position, value));
                            }
                        }
                    }
                }
                _ => {
                    let mut best: Option<(usize, usize, S::Score)> = None;
                    let mut tried_empty = false;
                    let candidates = match &nearby {
                        Some(owners) => Candidates::Nearby(
                            owners
                                .iter()
                                .copied()
                                .filter(|&owner| restriction.allows(owner)),
                        ),
                        None => Candidates::All(restriction.candidates(entity_count)),
                    };
                    for destination in candidates {
                        if !control.poll() {
                            break;
                        }
                        if crate::pinning::entity_is_pinned(
                            score_director,
                            descriptor_index,
                            destination,
                        ) {
                            continue;
                        }
                        let destination_len =
                            access.list_len(score_director.working_solution(), destination);
                        let coalesce = interchangeable_empty && destination_len == 0;
                        if coalesce && tried_empty {
                            continue;
                        }
                        let trial;
                        (element, trial) = best_on_entity(
                            access,
                            score_director,
                            &mut precedence_graph,
                            skip_empty_destinations,
                            destination,
                            destination_len,
                            element,
                            control,
                        );
                        if let Some((position, score)) = trial {
                            tried_empty |= coalesce;
                            if best.is_none_or(|(_, _, best_value)| score > best_value) {
                                best = Some((destination, position, score));
                            }
                        }
                    }
                    bests[remaining_index] = best.map(|(owner, position, score)| {
                        (
                            owner,
                            position,
                            RegretValue::new(score, Some(base.unwrap_or_else(S::Score::zero))),
                        )
                    });
                }
            }
            remaining[remaining_index].3 = Some(element);
        }

        let mut winner: Option<(usize, usize, usize, RegretValue<S::Score>)> = None;
        for (remaining_index, best) in bests.iter().enumerate() {
            if !control.poll() {
                break 'repair;
            }
            if remaining[remaining_index].3.is_none() {
                continue;
            }
            if let Some((entity, position, value)) = *best {
                if winner.is_none_or(|(_, _, _, winner_value)| value.compare(winner_value).is_gt())
                {
                    winner = Some((remaining_index, entity, position, value));
                }
            }
        }
        let Some((winner_index, entity, position, _)) = winner else {
            restore_remaining_elements(access, &placements, remaining, score_director);
            return RuinUndo::new();
        };
        if !control.edit() {
            break;
        }
        let (removed_index, _, _, element) = &mut remaining[winner_index];
        let Some(transferred) = element.take() else {
            unreachable!("the winning element must remain in its Option slot");
        };
        let removed_index = *removed_index;
        bests[winner_index] = None;
        score_director.before_variable_changed(descriptor_index, entity);
        access.list_insert(
            score_director.working_solution_mut(),
            entity,
            position,
            transferred,
        );
        score_director.after_variable_changed(descriptor_index, entity);
        placements.push((entity, position, removed_index));
        changed = cached.then_some(entity);
    }
    if !control.poll() {
        restore_remaining_elements(access, &placements, remaining, score_director);
        return RuinUndo::new();
    }
    placements
}

/// The owners a nearby recreate trials, ascending: the listed owners and the
/// first unpinned empty owner, or `None` to trial every owner.
fn nearby_owners<S, A, D>(
    access: &A,
    destinations: &RecreateDestinations,
    entity_count: usize,
    score_director: &D,
    control: &mut impl super::Control,
) -> Option<SmallVec<[usize; RECREATE_NEARBY_OWNERS + 1]>>
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let mut owners: SmallVec<[usize; RECREATE_NEARBY_OWNERS + 1]> =
        destinations.owners()?.collect();
    let descriptor_index = access.descriptor_index();
    let solution = score_director.working_solution();
    if let Some(empty) = (0..entity_count)
        .take_while(|_| control.poll())
        .find(|&owner| {
            access.list_len(solution, owner) == 0
                && !crate::pinning::entity_is_pinned(score_director, descriptor_index, owner)
        })
    {
        if let Err(position) = owners.binary_search(&empty) {
            owners.insert(position, empty);
        }
    }
    Some(owners)
}

/// The destinations one element trials, in ascending owner order.
enum Candidates<A, N> {
    All(A),
    Nearby(N),
}

impl<A, N> Iterator for Candidates<A, N>
where
    A: Iterator<Item = usize>,
    N: Iterator<Item = usize>,
{
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::All(all) => all.next(),
            Self::Nearby(nearby) => nearby.next(),
        }
    }
}

/// The score with `element` inserted at `(destination, position)`; the
/// element is removed again and handed back.
fn score_at<S, A, D>(
    access: &A,
    score_director: &mut D,
    destination: usize,
    position: usize,
    element: A::Element,
    control: &mut impl super::Control,
) -> (A::Element, Option<S::Score>)
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let descriptor_index = access.descriptor_index();
    if !control.edit() {
        return (element, None);
    }
    score_director.before_variable_changed(descriptor_index, destination);
    access.list_insert(
        score_director.working_solution_mut(),
        destination,
        position,
        element,
    );
    score_director.after_variable_changed(descriptor_index, destination);
    let score = control.score().then(|| score_director.calculate_score());
    score_director.before_variable_changed(descriptor_index, destination);
    let element = access.list_remove(score_director.working_solution_mut(), destination, position);
    score_director.after_variable_changed(descriptor_index, destination);
    (element, score)
}

/// The first best insertion of `element` into `destination`. Precedence
/// checks need the original neighbors; without them we can slide in place.
///
/// The destination's original list is retracted once, before its first
/// trial, and re-inserted once after its last: between two trials the
/// director sees only the trial list leaving and the next one arriving, so
/// each position costs one retraction and one insertion of the list rather
/// than two of each.
#[allow(clippy::too_many_arguments)]
fn best_on_entity<S, A, D, const NATIVE: bool>(
    access: &A,
    score_director: &mut D,
    precedence_graph: &mut RecreateGraph<A::Element>,
    skip_empty_destinations: bool,
    destination: usize,
    destination_len: usize,
    mut element: A::Element,
    control: &mut impl super::Control,
) -> (A::Element, Option<(usize, S::Score)>)
where
    S: PlanningSolution,
    A: super::TrialAdvance<S, NATIVE>,
    D: Director<S>,
{
    if skip_empty_destinations && !access.has_owner_binding() && destination_len == 0 {
        return (element, None);
    }
    // Use the live list length, not an extra pass over all owners.
    control.with_edits((destination_len as u64).saturating_add(1), |control| {
        let descriptor_index = access.descriptor_index();
        let mut best: Option<(usize, S::Score)> = None;
        if precedence_graph.is_none() {
            return sweep::best(
                access,
                score_director,
                destination,
                destination_len,
                element,
                control,
            );
        }
        let mut retracted = false;
        for position in 0..=destination_len {
            if !control.poll() {
                break;
            }
            match precedence_rejects(
                access,
                score_director,
                precedence_graph,
                destination,
                destination_len,
                position,
                &element,
                &mut RepairScan(control),
            ) {
                Some(true) => continue,
                Some(false) => {}
                None => break,
            }
            if !control.edit() {
                break;
            }
            if !retracted {
                score_director.before_variable_changed(descriptor_index, destination);
                retracted = true;
            }
            access.list_insert(
                score_director.working_solution_mut(),
                destination,
                position,
                element,
            );
            score_director.after_variable_changed(descriptor_index, destination);
            let score = control.score().then(|| score_director.calculate_score());
            score_director.before_variable_changed(descriptor_index, destination);
            element =
                access.list_remove(score_director.working_solution_mut(), destination, position);
            let Some(score) = score else {
                break;
            };
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((position, score));
            }
        }
        if retracted {
            score_director.after_variable_changed(descriptor_index, destination);
        }
        (element, best)
    })
}

#[allow(clippy::too_many_arguments)]
fn precedence_rejects<S, A, D>(
    access: &A,
    score_director: &D,
    precedence_graph: &mut RecreateGraph<A::Element>,
    destination: usize,
    destination_len: usize,
    position: usize,
    element: &A::Element,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<bool>
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    let Some((elements, graph)) = precedence_graph else {
        return Some(false);
    };
    let Some(element_node) = node_index(elements, element, work).ok()? else {
        return Some(false);
    };
    let solution = score_director.working_solution();
    let mut resolve = |pos| match access.list_get(solution, destination, pos) {
        Some(value) => node_index(elements, &value, work),
        None => Ok(None),
    };
    let previous = if position > 0 {
        resolve(position - 1).ok()?
    } else {
        None
    };
    let next = if position < destination_len {
        resolve(position).ok()?
    } else {
        None
    };
    graph.insertion_introduces_cycle(previous, element_node, next, work)
}
