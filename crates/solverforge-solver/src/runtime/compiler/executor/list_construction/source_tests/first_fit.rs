use super::*;
use crate::builder::context::CompiledListSlot;
use crate::builder::VariableSlot;
use crate::phase::construction::{
    FrozenRuntimeListConstructionSlot, FrozenScalarOrMixedConstruction, ScalarConstructionSchedule,
    ScalarOrMixedSlotOrder,
};
use crate::scope::SolverScope;
use crate::stats::{
    CandidateTraceDisposition, CandidateTraceExecutionPolicy, CandidateTraceHeader,
    CandidateTraceIdentity, CandidateTracePhasePlan,
};
use solverforge_config::{ConstructionHeuristicConfig, ConstructionHeuristicType};
use solverforge_core::domain::SolutionDescriptor;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

#[derive(Clone, Default)]
struct Plan {
    routes: [Vec<usize>; 2],
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    const HAS_PINNED_ENTITIES: bool = true;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }

    fn is_entity_pinned(&self, _: usize, owner: usize) -> bool {
        owner == 0
    }

    fn generated_list_owner_count(&self, _: usize) -> usize {
        self.routes.len()
    }

    fn generated_list(&self, _: usize, owner: usize) -> Option<&[usize]> {
        self.routes.get(owner).map(Vec::as_slice)
    }

    fn generated_list_mut(&mut self, _: usize, owner: usize) -> Option<&mut Vec<usize>> {
        self.routes.get_mut(owner)
    }
}

#[test]
fn first_fit_retries_blocked_generated_element_after_later_commit() {
    let list = ListVariableSlot::new(
        "Vehicle",
        |_: &Plan| 3,
        |p| p.routes.iter().flatten().copied().collect(),
        |p, o| p.routes[o].len(),
        |p, o, i| (i < p.routes[o].len()).then(|| p.routes[o].remove(i)),
        |p, o, i, v| p.routes[o].insert(i, v),
        |p, o, i| p.routes[o].get(i).copied(),
        |p, o, i, v| p.routes[o][i] = v,
        |p, o, i, j| p.routes[o][i..j].reverse(),
        |p, o, i, j| p.routes[o].drain(i..j).collect(),
        |p, o, i, vs| {
            p.routes[o].splice(i..i, vs);
        },
        |p, o, i| p.routes[o].remove(i),
        |p, o, i, v| p.routes[o].insert(i, v),
        |_, i| i,
        |_, v| *v,
        |p| p.routes.len(),
        DefaultCrossEntityDistanceMeter,
        DefaultCrossEntityDistanceMeter,
        "visits",
        0,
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
    .with_generated_list_access()
    .with_element_owner_fn(Some(|p, &element| {
        // Element zero is restricted to the pinned route until one is placed.
        Some(usize::from(element != 0 || p.routes[1].contains(&1)))
    }));
    let binding = CompiledListSlot::from_static(&list, 0, 0, 0);
    let model = crate::RuntimeModel::new(vec![VariableSlot::List(list)]);
    let slot = binding.bind(model.providers());
    let plan = Plan::default();
    let (mut source, unassigned) = bind_runtime_list_source(&slot, &plan).unwrap().into_parts();
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(plan, descriptor, |p, _| p.routes.len());
    let mut scope = SolverScope::new(director);
    scope.enable_candidate_trace(
        CandidateTraceHeader::new(
            String::new(),
            CandidateTraceExecutionPolicy::known("test", std::iter::empty::<(String, String)>()),
            CandidateTracePhasePlan::opaque("first_fit"),
            None,
        ),
        8,
    );
    scope.start_solving();
    let config = ConstructionHeuristicConfig {
        construction_heuristic_type: ConstructionHeuristicType::FirstFit,
        ..Default::default()
    };
    let phase = FrozenScalarOrMixedConstruction::new(
        ScalarConstructionSchedule::GlobalRuntimeSlotScan,
        &config,
        model.providers(),
        vec![FrozenRuntimeListConstructionSlot {
            slot,
            source_index: &mut source,
            unassigned,
        }],
        vec![ScalarOrMixedSlotOrder::List {
            list_index: 0,
            construction_slot_index: 0,
        }],
    );
    assert!(phase.solve(&mut scope));
    assert_eq!(scope.working_solution().routes, [vec![], vec![2, 0, 1]]);
    let trace = scope.stats().snapshot().candidate_trace.unwrap();
    let expected = [
        (0usize, 0, CandidateTraceDisposition::NotDoable),
        (1, 1, CandidateTraceDisposition::Applied),
        (0, 1, CandidateTraceDisposition::Applied),
        (2, 1, CandidateTraceDisposition::Applied),
    ];
    assert_eq!(trace.pulls.len(), expected.len());
    for (pull, (source, owner, disposition)) in trace.pulls.iter().zip(expected) {
        assert_eq!(
            pull.identity,
            Some(CandidateTraceIdentity::logical_move(
                0,
                "visits",
                "list_insertion",
                [source, owner, 0]
            ))
        );
        assert!(pull.dispositions.contains(&disposition));
    }
}
