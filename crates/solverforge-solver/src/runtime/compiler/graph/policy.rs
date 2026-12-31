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
) -> Option<Reason> {
    if !(2..=65535).contains(&enabled) {
        Some(Reason::EnabledCount)
    } else if order != UnionSelectionOrder::StratifiedRandom {
        Some(Reason::SelectionOrder)
    } else if weighting == UnionWeighting::CandidateCount {
        Some(Reason::CandidateCount)
    } else {
        None
    }
}

/// Frozen nodes move into executable selectors. Keep only the decisions and
/// path changes needed to render their provenance at terminal publication.
#[derive(Default)]
pub(in crate::runtime::compiler) struct Eligibility(Vec<Fact>);

#[derive(Clone, Copy)]
enum Reason {
    EnabledCount,
    SelectionOrder,
    CandidateCount,
    Eligible,
    Cartesian,
    Provider,
    ZeroWeight,
}

impl Reason {
    fn label(self) -> &'static str {
        match self {
            Self::EnabledCount => "enabled_count",
            Self::SelectionOrder => "selection_order",
            Self::CandidateCount => "candidate_count",
            Self::Eligible => "eligible",
            Self::Cartesian => "cartesian",
            Self::Provider => "provider",
            Self::ZeroWeight => "zero_weight",
        }
    }
}

// One byte per traversal event. Silent leaves advance the union index without
// retaining a numeric coordinate or producing a path in the report.
enum Fact {
    Selector,
    Child,
    Skip,
    Parent,
    Decision(Reason),
}

const _: () = assert!(std::mem::size_of::<Fact>() == 1);

impl Eligibility {
    fn record(&mut self, reason: Reason) {
        self.0.push(Fact::Decision(reason));
    }

    pub(in crate::runtime::compiler) fn report(&self) -> String {
        let mut path = String::new();
        let mut report = String::new();
        Self::write_branch(&mut self.0.iter(), &mut path, &mut report);
        report
    }

    fn write_branch(
        events: &mut std::slice::Iter<'_, Fact>,
        path: &mut String,
        report: &mut String,
    ) {
        let mut index = 0usize;
        while let Some(fact) = events.next() {
            match fact {
                Fact::Parent => break,
                Fact::Skip => index += 1,
                Fact::Selector | Fact::Child => {
                    let offset = path.len();
                    if matches!(fact, Fact::Selector) {
                        path.push_str(".selector");
                    } else {
                        write!(path, "[{index}]").unwrap();
                        index += 1;
                    }
                    Self::write_branch(events, path, report);
                    path.truncate(offset);
                }
                Fact::Decision(reason) => {
                    if !report.is_empty() {
                        report.push(';');
                    }
                    write!(report, "root{path}={}", reason.label()).unwrap();
                }
            }
        }
    }
}

impl<S, V, DM, IDM> CompiledSelectorGraph<S, V, DM, IDM> {
    pub(in crate::runtime::compiler) fn eligible(&self) -> bool {
        self.visit_choices(self.root, None)
    }

    pub(in crate::runtime::compiler) fn eligibility_facts(&self) -> Eligibility {
        let mut trace = Eligibility::default();
        self.visit_choices(self.root, Some(&mut trace));
        trace
    }

    fn visit_choices(&self, id: CompiledSelectorNodeId, trace: Option<&mut Eligibility>) -> bool {
        let reason = match self.node(id) {
            Node::Limited { selector, .. } => {
                let Some(t) = trace else {
                    return self.visit_choices(*selector, None);
                };
                t.0.push(Fact::Selector);
                let found = self.visit_choices(*selector, Some(t));
                t.0.push(Fact::Parent);
                return found;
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
            .then_some(Reason::SelectionOrder),
            Node::Cartesian { .. } => Some(Reason::Cartesian),
            Node::Provider { .. } => Some(Reason::Provider),
            Node::List { .. } | Node::Scalar { .. } => return false,
        };
        if let Some(t) = trace {
            t.record(reason.unwrap_or(Reason::Eligible));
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
    t.record(exclusion.unwrap_or(Reason::Eligible));
    for i in 0..len {
        let offset = t.0.len();
        t.0.push(Fact::Child);
        if enabled(i) {
            found |= visit(i, Some(t));
        } else {
            t.record(Reason::ZeroWeight);
        }
        if t.0.len() == offset + 1 {
            t.0[offset] = Fact::Skip;
        } else {
            t.0.push(Fact::Parent);
        }
    }
    found
}

impl<S, V, DM, IDM> super::DefaultRuntimeBindings<S, V, DM, IDM> {
    pub(in crate::runtime::compiler) fn default_eligible(&self) -> bool {
        self.visit_default(None)
    }
    pub(in crate::runtime::compiler) fn default_eligibility_facts(&self) -> Eligibility {
        let mut trace = Eligibility::default();
        self.visit_default(Some(&mut trace));
        trace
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
