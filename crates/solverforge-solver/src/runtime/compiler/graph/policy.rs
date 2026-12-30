//! Eligibility comes from frozen nodes, including the resolved candidate order
//! and the distinction between an assignment group and a provider.
use super::{
    CompiledSelectorGraph, CompiledSelectorNode as Node, CompiledSelectorNodeId, SelectionOrder,
    UnionSelectionOrder, UnionWeighting,
};
use crate::heuristic::selector::decorator::vec_union::FixedWeights;
use std::fmt::Write;

fn union_exclusion(
    order: UnionSelectionOrder,
    weighting: UnionWeighting,
    enabled: usize,
) -> Option<&'static str> {
    if !(2..=65535).contains(&enabled) {
        Some("enabled_count")
    } else if order != UnionSelectionOrder::StratifiedRandom {
        Some("selection_order")
    } else if weighting == UnionWeighting::CandidateCount {
        Some("candidate_count")
    } else {
        None
    }
}

/// Compilation asks only whether a choice exists. When publishing the plan,
/// visit every reachable decision and retain declaration paths, never pulls.
#[derive(Default)]
struct Eligibility {
    path: String,
    report: String,
}

impl Eligibility {
    fn record(&mut self, reason: &str) {
        if !self.report.is_empty() {
            self.report.push(';');
        }
        write!(self.report, "root{}={reason}", self.path).unwrap();
    }
}

impl<S, V, DM, IDM> CompiledSelectorGraph<S, V, DM, IDM> {
    pub(in crate::runtime::compiler) fn eligible(&self) -> bool {
        self.visit_choices(self.root, None)
    }

    pub(in crate::runtime::compiler) fn eligibility_report(&self) -> String {
        let mut trace = Eligibility::default();
        self.visit_choices(self.root, Some(&mut trace));
        trace.report
    }

    fn visit_choices(
        &self,
        id: CompiledSelectorNodeId,
        mut trace: Option<&mut Eligibility>,
    ) -> bool {
        let reason = match self.node(id) {
            Node::Limited { selector, .. } => {
                if let Some(t) = &mut trace {
                    t.path.push_str(".selector");
                }
                return self.visit_choices(*selector, trace);
            }
            Node::Union {
                selection_order,
                weighting,
                weights,
                children,
            } => {
                return visit_union(
                    *selection_order,
                    *weighting,
                    weights,
                    children.len(),
                    trace,
                    |i, t| self.visit_choices(children[i], t),
                );
            }
            Node::GroupedScalar {
                candidate_order, ..
            } => (!matches!(
                candidate_order,
                SelectionOrder::Random | SelectionOrder::Shuffled
            ))
            .then_some("selection_order"),
            Node::Cartesian { .. } => Some("cartesian"),
            Node::Provider { .. } => Some("provider"),
            Node::List { .. } | Node::Scalar { .. } => return false,
        };
        if let Some(t) = trace {
            t.record(reason.unwrap_or("eligible"));
        }
        reason.is_none()
    }
}

fn visit_union(
    order: UnionSelectionOrder,
    weighting: UnionWeighting,
    weights: &FixedWeights,
    len: usize,
    trace: Option<&mut Eligibility>,
    visit: impl Fn(usize, Option<&mut Eligibility>) -> bool,
) -> bool {
    let enabled = |i: usize| weighting != UnionWeighting::Fixed || weights.weight(i) != 0;
    let count = if weighting == UnionWeighting::Fixed {
        weights.enabled()
    } else {
        len
    };
    let exclusion = union_exclusion(order, weighting, count);
    let Some(t) = trace else {
        return exclusion.is_none() || (0..len).any(|i| enabled(i) && visit(i, None));
    };
    let mut found = exclusion.is_none();
    t.record(exclusion.unwrap_or("eligible"));
    for i in 0..len {
        let offset = t.path.len();
        write!(t.path, "[{i}]").unwrap();
        if enabled(i) {
            found |= visit(i, Some(t));
        } else {
            t.record("zero_weight");
        }
        t.path.truncate(offset);
    }
    found
}

impl<S, V, DM, IDM> super::DefaultRuntimeBindings<S, V, DM, IDM> {
    pub(in crate::runtime::compiler) fn default_eligible(&self) -> bool {
        self.visit_default(None)
    }
    pub(in crate::runtime::compiler) fn default_eligibility_report(&self) -> (bool, String) {
        let mut trace = Eligibility::default();
        let eligible = self.visit_default(Some(&mut trace));
        (eligible, trace.report)
    }
    fn visit_default(&self, trace: Option<&mut Eligibility>) -> bool {
        let Some(plan) = &self.local_search_plan else {
            return false;
        };
        // Every default family has positive cost weight; no lane is disabled.
        let nodes = &self.local_search_nodes;
        visit_union(
            plan.selection_order,
            UnionWeighting::Equal,
            &Default::default(),
            nodes.len(),
            trace,
            |i, t| nodes[i].visit_choices(nodes[i].root, t),
        )
    }
}
