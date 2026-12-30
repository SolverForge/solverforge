//! Exact list binding and target provenance for omitted selectors.
use std::any::TypeId;

use solverforge_config::{MoveSelectorConfig, SelectionOrder};
use solverforge_core::domain::{
    EntityDescriptor, PlanningSolution, SolutionDescriptor, VariableDescriptor,
};
use solverforge_core::score::SoftScore;

use super::super::{
    defaults::compile_default_runtime_bindings, graph::CompiledSelectorNode,
    selector_tree::compile_selector,
};
use crate::builder::{ListVariableSlot, RuntimeModel, VariableSlot};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter as Meter;

#[derive(Clone, Debug)]
struct Plan(Option<SoftScore>);
impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.0
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.0 = score;
    }
}

fn slot(index: usize) -> ListVariableSlot<Plan, usize, Meter, Meter> {
    ListVariableSlot::new(
        "Owner",
        |_| 0,
        |_| vec![],
        |_, _| 0,
        |_, _, _| None,
        |_, _, _, _| {},
        |_, _, _| None,
        |_, _, _, _| {},
        |_, _, _, _| {},
        |_, _, _, _| vec![],
        |_, _, _, _| {},
        |_, _, _| unreachable!(),
        |_, _, _, _| {},
        |_, i| i,
        crate::builder::context::list::usize_element_source_key,
        |_| 0,
        Meter,
        Meter,
        "items",
        index,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
}

#[test]
fn paired_defaults_bind_only_the_declared_slot_even_when_names_match() {
    let entity = |collection| {
        EntityDescriptor::new("Owner", TypeId::of::<Vec<usize>>(), collection)
            .with_variable(VariableDescriptor::list("items"))
    };
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>())
        .with_entity(entity("first"))
        .with_entity(entity("second"));
    let model = RuntimeModel::new(vec![
        VariableSlot::List(slot(1).with_element_group_fn(Some(|_, _, _| {}))),
        VariableSlot::List(slot(0).with_precedence_hooks(Some(|_, _| 1), Some(|_, _, _| {}))),
    ]);
    let bindings = compile_default_runtime_bindings(&descriptor, &model, true, Some(41)).unwrap();
    let plan = bindings.local_search_plan.unwrap();
    let trace = plan.candidate_trace_selector_children();
    assert_eq!(plan.selectors.len(), bindings.local_search_nodes.len());
    let mut order = Vec::new();
    for (i, graph) in bindings.local_search_nodes.into_iter().enumerate() {
        let (nodes, _) = graph.into_parts();
        let [Some(CompiledSelectorNode::List { slots, .. })] = nodes.as_slice() else {
            panic!("expected one list leaf")
        };
        assert_eq!(slots.len(), 1);
        assert_eq!(plan.selectors[i].slots, [slots[0].identity()]);
        let target = match &plan.selectors[i].config {
            MoveSelectorConfig::ListGroupChangeMoveSelector(c) => &c.target,
            MoveSelectorConfig::ListGroupSwapMoveSelector(c) => &c.target,
            MoveSelectorConfig::ListPrecedenceMoveSelector(c) => &c.target,
            MoveSelectorConfig::ListPermuteMoveSelector(c) => &c.target,
            _ => continue,
        };
        assert!(target.entity_class.is_none() && target.variable_name.is_none());
        let signature = &trace[i]
            .attributes
            .iter()
            .find(|a| a.key == "config")
            .unwrap()
            .value;
        assert!(signature.ends_with("target=Owner:items)"));
        order.push((
            plan.selectors[i].family.trace_label(),
            plan.selectors[i].slots[0].descriptor_index,
        ));
    }
    assert_eq!(
        order,
        [
            ("list_group_change", 1),
            ("list_group_swap", 1),
            ("list_precedence", 0),
            ("list_permute", 0)
        ]
    );
    let explicit = compile_selector(
        &MoveSelectorConfig::ListChangeMoveSelector(Default::default()),
        SelectionOrder::Random,
        "explicit",
        &descriptor,
        &model,
    )
    .unwrap();
    let (nodes, _) = explicit.into_parts();
    let [Some(CompiledSelectorNode::List { slots, .. })] = nodes.as_slice() else {
        panic!("expected one explicit leaf")
    };
    assert_eq!(
        slots
            .iter()
            .map(|s| s.identity().descriptor_index)
            .collect::<Vec<_>>(),
        [1, 0]
    );
}
