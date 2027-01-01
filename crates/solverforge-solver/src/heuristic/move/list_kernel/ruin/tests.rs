use super::{ruin_trial, RecreateDestinations, RuinSources};
use crate::heuristic::r#move::list_kernel::{RepairBudget, StaticListRuinAccess};
use solverforge_core::domain::{PlanningSolution, SolutionDescriptor};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;
use std::cell::Cell;

#[derive(Clone, Debug)]
struct Plan {
    route: Vec<usize>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

#[test]
fn cancel_during_source_ordering_restores_spilled_removals_before_recreate() {
    let mut director = ScoreDirector::<Plan, ()>::simple(
        Plan {
            route: (0..35).collect(),
            score: None,
        },
        SolutionDescriptor::new("Plan", TypeId::of::<Plan>()),
        |_, _| 1,
    );
    let original = director.calculate_score();
    let access = StaticListRuinAccess::<Plan, usize> {
        entity_count: |_| panic!("interrupted removal must not enter recreate"),
        list_len: |s, _| s.route.len(),
        list_get: |s, _, i| s.route.get(i).copied(),
        list_remove: |s, _, i| s.route.remove(i),
        list_insert: |s, _, i, value| s.route.insert(i, value),
        element_owner_fn: None,
        precedence_element_count: None,
        precedence_index_to_element: None,
        precedence_successors_fn: None,
        variable_name: "route",
        descriptor_index: 0,
        list_field: None,
    };
    let mut sources = RuinSources::new();
    sources.push(0, (1..35).step_by(2));
    let removals = sources.position_count();
    for cut in [removals - 1, removals + 2, removals + removals / 2] {
        let polls = Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            polls.get() == cut
        };
        let mut budget = RepairBudget::new(&stop, None);
        let steps = ruin_trial(
            &access,
            &sources,
            false,
            &RecreateDestinations::ALL,
            &mut director,
            &mut budget,
        );
        assert!(budget.interrupted && steps.is_empty());
        assert_eq!(polls.get(), cut);
        assert_eq!(budget.record.edits, removals.min(cut - 1) as u64);
        assert_eq!(budget.record.scores, 0);
        assert!(director.working_solution().route.iter().copied().eq(0..35));
        assert_eq!(director.calculate_score(), original);
    }
}
