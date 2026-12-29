use super::CandidateTraceTelemetry;
use crate::stats::choice::Cost;

/// Logical operations attributed to one decision edge, excluding elapsed time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchChoiceWork {
    /// Cursor openings.
    pub opens: u128,
    /// Pressure keys computed.
    pub pressure_keys: u128,
    /// Ordering comparisons.
    pub comparisons: u128,
    /// Rows indexed.
    pub index_rows: u128,
    /// Candidate probes.
    pub probes: u128,
    /// Endpoints inspected.
    pub endpoints: u128,
    /// Score calculations.
    pub scores: u128,
    /// Trial reversals.
    pub undos: u128,
}
impl From<Cost> for SearchChoiceWork {
    fn from(cost: Cost) -> Self {
        Self {
            opens: cost.opens,
            pressure_keys: cost.pressure_keys,
            comparisons: cost.comparisons,
            index_rows: cost.index_rows,
            probes: cost.probes,
            endpoints: cost.endpoints,
            scores: cost.scores,
            undos: cost.undos,
        }
    }
}

/// First consumed turn that differs from retaining the previous window's weights.
/// Attempt numbers are one-based within the same scheduler and search context.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchChoiceRedirect {
    /// Number of consumed attempts when the weights changed.
    pub updated_after: u64,
    /// Consumed attempt that first took a different lane.
    pub attempt: u64,
    /// Lane that the previous weights would have selected.
    pub previous_lane: usize,
    /// Selected lane's previous configured window weight and total, before exhaustion.
    pub before: (u64, u128),
    /// Selected lane's new window weight and total, before exhaustion.
    pub after: (u64, u128),
}

/// One compiled decision edge. Nested decisions can share the same committed move.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchChoiceOutcome {
    /// Zero-based local search invocation in trace order.
    pub search: usize,
    /// Compiled selector occurrence within the search.
    pub node: usize,
    /// Edge within the node, including appended assignment family edges.
    pub lane: usize,
    /// Pulls consumed, including failed pulls.
    pub attempts: u64,
    /// Consumed evaluations.
    pub evaluated: u64,
    /// Rejected evaluations.
    pub rejected: u64,
    /// Applied winners passing through this edge.
    pub commits: u64,
    /// Applied winners improving the incumbent.
    pub new_bests: u64,
    /// Commits earning direct progress credit before weighting.
    pub credited_commits: u64,
    /// Commits returning to feasibility, including returns to a previous score.
    pub restorations: u64,
    /// Commits matching a recent fingerprint in the same context. Only available
    /// signatures participate; a match does not establish move equality.
    pub repeated_fingerprints: u64,
    /// Commits made while the adaptive scheduler was in repair mode.
    pub repair_commits: u64,
    /// Commits made while the adaptive scheduler was in plateau mode.
    pub plateau_commits: u64,
    /// Consumed work, inclusive of nested choices.
    pub work: SearchChoiceWork,
    /// Discarded pulls, excluded from attempts and learning.
    pub speculative_attempts: u64,
    /// Discarded work, excluded from consumed work.
    pub speculative_work: SearchChoiceWork,
    /// Search-wide context transitions, repeated for each edge.
    pub context_changes: u64,
    /// Final active-context scheduler share (weight, total), absent without a learned scheduler.
    pub final_share: Option<(u64, u128)>,
    /// First observed redirect to this lane, if captured before another in its context.
    pub redirect: Option<SearchChoiceRedirect>,
}

impl CandidateTraceTelemetry {
    /// Iterates decision totals for the latest problem revision only.
    /// A problem change resets invocation numbering, not the solve-wide pull prefix.
    pub fn search_choices(&self) -> impl Iterator<Item = SearchChoiceOutcome> + '_ {
        self.choices
            .iter()
            .enumerate()
            .flat_map(|(search, report)| {
                report
                    .nodes
                    .iter()
                    .enumerate()
                    .flat_map(move |(node, edges)| {
                        edges
                            .iter()
                            .enumerate()
                            .map(move |(lane, counts)| SearchChoiceOutcome {
                                search,
                                node,
                                lane,
                                attempts: counts.attempts,
                                evaluated: counts.evaluated,
                                rejected: counts.rejected,
                                commits: counts.committed,
                                new_bests: counts.incumbent_gains,
                                credited_commits: counts.credited_commits,
                                restorations: counts.restorations,
                                repeated_fingerprints: counts.repeated_fingerprints,
                                repair_commits: counts.repair_commits,
                                plateau_commits: counts.plateau_commits,
                                work: counts.work.into(),
                                speculative_attempts: counts.speculative,
                                speculative_work: counts.speculative_work.into(),
                                context_changes: report.context_changes,
                                final_share: report.shares[node][lane],
                                redirect: report.redirects.get(&(node, lane)).copied(),
                            })
                    })
            })
    }
}
