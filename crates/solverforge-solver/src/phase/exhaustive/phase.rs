//! ExhaustiveSearchPhase implementation.

use std::collections::BinaryHeap;
use std::fmt::Debug;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::phase::Phase;
use crate::scope::ProgressCallback;
use crate::scope::{PhaseScope, SolverScope};

use super::config::ExhaustiveSearchConfig;
use super::decider::ExhaustiveSearchDecider;
use super::exploration_type::ExplorationType;
use super::node::ExhaustiveSearchNode;
use super::priority_node::PriorityNode;

/// Exhaustive search phase that explores all possible solutions.
///
/// This phase systematically explores the solution space using a
/// branch-and-bound algorithm. It maintains a tree of partial solutions
/// and uses pruning to avoid exploring branches that cannot improve
/// on the best solution found.
///
/// # Type Parameters
/// * `Dec` - The decider type that generates child nodes
///
/// # Example
///
/// ```
/// use solverforge_solver::{ExhaustiveSearchPhase, SimpleDecider, ExhaustiveSearchConfig};
/// use solverforge_core::domain::PlanningSolution;
/// use solverforge_core::score::SoftScore;
///
/// #[derive(Clone, Debug)]
/// struct MySolution {
///     values: Vec<Option<i32>>,
///     score: Option<SoftScore>,
/// }
///
/// impl PlanningSolution for MySolution {
///     type Score = SoftScore;
///     fn score(&self) -> Option<Self::Score> { self.score }
///     fn set_score(&mut self, score: Option<Self::Score>) { self.score = score; }
/// }
///
/// fn set_value(s: &mut MySolution, idx: usize, v: Option<i32>) {
///     if let Some(slot) = s.values.get_mut(idx) { *slot = v; }
/// }
///
/// let decider = SimpleDecider::<MySolution, i32>::new(0, "value", vec![1, 2, 3], set_value);
/// let phase = ExhaustiveSearchPhase::depth_first(decider);
/// ```
pub struct ExhaustiveSearchPhase<Dec> {
    // The decider that generates child nodes.
    decider: Dec,
    // Configuration for this phase.
    config: ExhaustiveSearchConfig,
}

impl<Dec: Debug> Debug for ExhaustiveSearchPhase<Dec> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExhaustiveSearchPhase")
            .field("decider", &self.decider)
            .field("config", &self.config)
            .finish()
    }
}

impl<Dec> ExhaustiveSearchPhase<Dec> {
    /// Creates the phase with `config`.
    pub fn new(decider: Dec, config: ExhaustiveSearchConfig) -> Self {
        Self { decider, config }
    }

    /// Creates a depth-first phase with the default limits.
    pub fn depth_first(decider: Dec) -> Self {
        Self::new(
            decider,
            ExhaustiveSearchConfig {
                exploration_type: ExplorationType::DepthFirst,
                ..Default::default()
            },
        )
    }

    /// Creates a breadth-first phase with the default limits.
    pub fn breadth_first(decider: Dec) -> Self {
        Self::new(
            decider,
            ExhaustiveSearchConfig {
                exploration_type: ExplorationType::BreadthFirst,
                ..Default::default()
            },
        )
    }

    /// Creates a score-first phase with the default limits.
    pub fn score_first(decider: Dec) -> Self {
        Self::new(
            decider,
            ExhaustiveSearchConfig {
                exploration_type: ExplorationType::ScoreFirst,
                ..Default::default()
            },
        )
    }

    /// The phase type name, `ExhaustiveSearch`.
    pub fn phase_type_name(&self) -> &'static str {
        "ExhaustiveSearch"
    }

    fn apply_node_path<'t, 'a, S, D, BestCb>(
        &self,
        phase_scope: &mut PhaseScope<'t, 'a, S, D, BestCb>,
        all_nodes: &[ExhaustiveSearchNode<S>],
        node: &ExhaustiveSearchNode<S>,
    ) where
        S: PlanningSolution,
        D: Director<S>,
        BestCb: ProgressCallback<S>,
        Dec: ExhaustiveSearchDecider<S, D>,
    {
        phase_scope.mutate(|score_director| {
            self.decider.reset_assignments(score_director);
            for assignment in node.assignment_path(all_nodes) {
                self.decider.apply_assignment(assignment, score_director);
            }
        });
    }
}

impl<S, D, BestCb, Dec> Phase<S, D, BestCb> for ExhaustiveSearchPhase<Dec>
where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    Dec: ExhaustiveSearchDecider<S, D>,
{
    fn solve(&mut self, solver_scope: &mut SolverScope<S, D, BestCb>) {
        let mut phase_scope = PhaseScope::with_phase_type(solver_scope, 0, "ExhaustiveSearch");

        if phase_scope.solver_scope_mut().should_terminate() {
            return;
        }

        // Get total entities
        let total_entities = self.decider.total_entities(phase_scope.score_director());
        if total_entities == 0 {
            return;
        }

        // Calculate initial score
        let initial_score = phase_scope.calculate_score();

        // Create root node
        let root = ExhaustiveSearchNode::root(initial_score);

        // Only a leaf that beats the incumbent may replace it on exit.
        let mut best_score = phase_scope.solver_scope().best_score().copied();
        let mut best_leaf = None;
        // Resetting the root discards the initial assignments. Keep a fallback
        // only when the scope has no incumbent to restore on an early stop.
        let initial = phase_scope
            .solver_scope()
            .best_solution()
            .is_none()
            .then(|| phase_scope.score_director().clone_working_solution());
        let mut nodes_explored: u64 = 0;
        let mut bounded = false;

        // Priority queue for node exploration
        let mut frontier: BinaryHeap<PriorityNode<S>> = BinaryHeap::new();
        frontier.push(PriorityNode::new(0, root, self.config.exploration_type));

        // Node storage
        let mut all_nodes: Vec<ExhaustiveSearchNode<S>> = Vec::new();

        while let Some(priority_node) = frontier.pop() {
            if phase_scope.solver_scope_mut().should_terminate() {
                break;
            }

            let node = priority_node.node;
            let node_index = all_nodes.len();

            // Check node limit
            if let Some(limit) = self.config.node_limit {
                if nodes_explored >= limit {
                    bounded = true;
                    break;
                }
            }

            // Check depth limit
            if let Some(limit) = self.config.depth_limit {
                if node.depth() >= limit && !node.is_leaf(total_entities) {
                    bounded = true;
                    continue;
                }
            }

            // Check pruning
            if self.config.enable_pruning {
                if let Some(ref best) = best_score {
                    if node.can_prune(best) {
                        continue;
                    }
                }
            }

            nodes_explored += 1;
            phase_scope.increment_step_count();
            self.apply_node_path(&mut phase_scope, &all_nodes, &node);
            let current_score = phase_scope.calculate_score();
            let mut node = node;
            node.set_score(current_score);

            // Check if this is a complete solution (leaf node)
            if node.is_leaf(total_entities) {
                let is_better = match &best_score {
                    None => true,
                    Some(best) => current_score > *best,
                };

                if is_better {
                    best_score = Some(current_score);
                    best_leaf = Some(node_index);
                    phase_scope.update_best_solution();
                }

                all_nodes.push(node);
                continue;
            }

            // Expand node to generate children
            let children = self
                .decider
                .expand(node_index, &node, phase_scope.score_director_mut());

            // Store current node
            all_nodes.push(node);

            // Add children to frontier
            for child in children {
                // Skip if prunable
                if self.config.enable_pruning {
                    if let Some(ref best) = best_score {
                        if child.can_prune(best) {
                            continue;
                        }
                    }
                }

                let child_index = all_nodes.len() + frontier.len();
                frontier.push(PriorityNode::new(
                    child_index,
                    child,
                    self.config.exploration_type,
                ));
            }
        }

        // The configured runner publishes the working solution after a custom
        // phase. A partial node or a worse final leaf must not escape here.
        if let Some(index) = best_leaf {
            if index + 1 != all_nodes.len() {
                self.apply_node_path(&mut phase_scope, &all_nodes, &all_nodes[index]);
                phase_scope.calculate_score();
            }
        } else if nodes_explored > 0 {
            let solution = initial.unwrap_or_else(|| {
                phase_scope
                    .solver_scope()
                    .best_solution()
                    .expect("no leaf replaced the incumbent")
                    .clone()
            });
            phase_scope
                .solver_scope_mut()
                .replace_working_solution_and_reinitialize(solution);
        }

        if bounded {
            phase_scope.solver_scope_mut().mark_terminated_by_config();
        }
    }

    fn phase_type_name(&self) -> &'static str {
        "ExhaustiveSearch"
    }
}

#[cfg(test)]
#[path = "phase_tests.rs"]
mod tests;
