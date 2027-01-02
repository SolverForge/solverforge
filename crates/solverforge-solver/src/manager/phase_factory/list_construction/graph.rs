//! Precedence setup shared by source ranking, frontier regret and dispatch.

use solverforge_core::domain::PlanningSolution;

use super::ScoredListConstructionAccess;
use crate::builder::context::RuntimeListSourceIndex;
use crate::phase::control::GENERATION_POLL_INTERVAL;

#[cfg(test)]
mod tests;

pub(super) struct PrecedenceGraph {
    pub(super) successors: Vec<Vec<usize>>,
    pub(super) predecessor_counts: Vec<usize>,
    pub(super) durations: Vec<usize>,
}

// Count edges as well as vertices so a single dense row cannot defer control.
fn scan_guard(mut stopped: impl FnMut() -> bool) -> impl FnMut(bool) -> Option<()> {
    let mut work = 0usize;
    move |restart| {
        if restart || work == 0 {
            if stopped() {
                return None;
            }
            work = GENERATION_POLL_INTERVAL;
        }
        work -= 1;
        Some(())
    }
}

// Sources can include many already placed elements outside the frontier.
fn source_positions(count: usize, stopped: &mut impl FnMut() -> bool) -> Option<Vec<usize>> {
    if count > GENERATION_POLL_INTERVAL && stopped() {
        return None;
    }
    let mut positions = Vec::with_capacity(count);
    while positions.len() < count {
        if !positions.is_empty() && stopped() {
            return None;
        }
        positions.resize(
            (positions.len() + GENERATION_POLL_INTERVAL).min(count),
            usize::MAX,
        );
    }
    Some(positions)
}

pub(super) fn build_precedence_graph<S, A>(
    access: &A,
    solution: &S,
    source_index: &RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    mut stopped: impl FnMut() -> bool,
) -> Option<PrecedenceGraph>
where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
{
    let source_count = source_index.source_count();
    let mut positions = source_positions(source_count, &mut stopped)?;
    if (!entries.is_empty() || source_count >= GENERATION_POLL_INTERVAL) && stopped() {
        return None;
    }
    let mut successors = Vec::with_capacity(entries.len());
    let mut predecessor_counts = Vec::with_capacity(entries.len());
    let mut durations = Vec::with_capacity(entries.len());
    for (position, entry) in entries.iter().enumerate() {
        if position != 0 && position.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        let slot = positions.get_mut(*entry)?;
        if *slot != usize::MAX {
            return None;
        }
        *slot = position;
        successors.push(Vec::new());
        predecessor_counts.push(0usize);
        durations.push(access.precedence_duration(solution, source_index.element(*entry))?);
    }
    let mut check = scan_guard(stopped);
    let mut successor_sources = Vec::new();
    for (from_position, entry) in entries.iter().enumerate() {
        check(false)?;
        successor_sources.clear();
        if !access.extend_precedence_successor_source_indices(
            solution,
            source_index.element(*entry),
            source_index,
            &mut successor_sources,
        ) {
            return None;
        }
        // The access hook emits a whole row at once. Check control before
        // indexing a large result rather than spending another interval first.
        let mut restart = successor_sources.len() >= GENERATION_POLL_INTERVAL;
        for successor_source in &successor_sources {
            check(restart)?;
            restart = false;
            if let Some(&to_position) = positions
                .get(*successor_source)
                .filter(|&&pos| pos != usize::MAX)
            {
                successors[from_position].push(to_position);
                predecessor_counts[to_position] += 1;
            }
        }
    }
    Some(PrecedenceGraph {
        successors,
        predecessor_counts,
        durations,
    })
}

pub(super) enum FrontierEvent {
    Ready(usize),
    Placed(usize),
}

pub(super) fn topological_order(
    successors: &[Vec<usize>],
    remaining: &mut [usize],
    mut observe: impl FnMut(FrontierEvent),
    stopped: impl FnMut() -> bool,
) -> Option<Vec<usize>> {
    let mut check = scan_guard(stopped);
    let mut ready = Vec::new();
    for (index, &count) in remaining.iter().enumerate() {
        check(false)?;
        if count == 0 {
            observe(FrontierEvent::Ready(index));
            ready.push(index);
        }
    }
    let mut order = Vec::with_capacity(successors.len());
    while let Some(index) = ready.pop() {
        check(false)?;
        observe(FrontierEvent::Placed(index));
        order.push(index);
        for &successor in &successors[index] {
            check(false)?;
            remaining[successor] -= 1;
            if remaining[successor] == 0 {
                observe(FrontierEvent::Ready(successor));
                ready.push(successor);
            }
        }
    }
    (order.len() == successors.len()).then_some(order)
}

pub(super) fn downstream_durations(
    successors: &[Vec<usize>],
    mut downstream: Vec<usize>,
    mut duration: impl FnMut(usize, usize) -> usize,
    mut visit_edge: impl FnMut(usize),
    topological_order: &[usize],
    stopped: impl FnMut() -> bool,
) -> Option<Vec<usize>> {
    let mut check = scan_guard(stopped);
    for &index in topological_order.iter().rev() {
        check(false)?;
        let mut tail = 0;
        for &successor in &successors[index] {
            check(false)?;
            visit_edge(successor);
            tail = tail.max(downstream[successor]);
        }
        downstream[index] = duration(index, downstream[index]).saturating_add(tail);
    }
    Some(downstream)
}

// Ranking alone consumes the counts. Only frontier construction needs to
// retain the original graph for a second walk after sorting.
pub(super) fn ranked_durations<S, A>(
    access: &A,
    solution: &S,
    source_index: &RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    stopped: impl Fn() -> bool,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
{
    let mut graph = build_precedence_graph(access, solution, source_index, entries, &stopped)?;
    let order = topological_order(
        &graph.successors,
        &mut graph.predecessor_counts,
        |_| {},
        &stopped,
    )?;
    downstream_durations(
        &graph.successors,
        graph.durations,
        |_, d| d,
        |_| {},
        &order,
        stopped,
    )
}
