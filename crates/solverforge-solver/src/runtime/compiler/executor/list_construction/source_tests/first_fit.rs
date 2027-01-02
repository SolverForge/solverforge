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
use solverforge_core::score::HardSoftScore;
use solverforge_scoring::ScoreDirector;
use std::any::TypeId;

#[derive(Clone, Default)]
struct Plan {
    routes: [Vec<usize>; 2],
    allow_first_owner: bool,
    score: Option<HardSoftScore>,
}

impl PlanningSolution for Plan {
    type Score = HardSoftScore;
    const HAS_PINNED_ENTITIES: bool = true;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }

    fn is_entity_pinned(&self, _: usize, owner: usize) -> bool {
        owner == 0 && !self.allow_first_owner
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

type List =
    ListVariableSlot<Plan, usize, DefaultCrossEntityDistanceMeter, DefaultCrossEntityDistanceMeter>;

fn generated_list() -> List {
    ListVariableSlot::new(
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
}

fn solve_first_fit<
    D: solverforge_scoring::Director<Plan>,
    C: crate::scope::ProgressCallback<Plan>,
>(
    list: List,
    scope: &mut SolverScope<'_, Plan, D, C>,
) -> bool {
    let binding = CompiledListSlot::from_static(&list, 0, 0, 0);
    let model = crate::RuntimeModel::new(vec![VariableSlot::List(list)]);
    let slot = binding.bind(model.providers());
    let (mut source, unassigned) = bind_runtime_list_source(&slot, scope.working_solution())
        .unwrap()
        .into_parts();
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
    phase.solve(scope)
}

#[test]
fn first_fit_last_trial_honors_callback_cancellation_but_commits_at_exact_allowance() {
    use crate::scope::{SolverProgressKind, SolverProgressRef};
    use std::sync::atomic::AtomicBool;

    for cancel in [false, true] {
        let terminate = AtomicBool::new(false);
        let reports = AtomicUsize::new(0);
        let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
        let director = ScoreDirector::simple(Plan::default(), descriptor, |p, _| p.routes.len());
        let mut scope = SolverScope::new_with_callback(
            director,
            |progress: SolverProgressRef<'_, Plan>| {
                if progress.kind == SolverProgressKind::Progress {
                    assert_eq!(progress.telemetry.moves_evaluated, 1);
                    assert_eq!(progress.telemetry.moves_applied, 0);
                    reports.fetch_add(1, Ordering::SeqCst);
                    terminate.store(cancel, Ordering::SeqCst);
                }
            },
            Some(&terminate),
            None,
        );
        scope.inphase_move_count_limit = Some(1);
        scope.inphase_score_calc_count_limit = Some(1);
        let list = generated_list().with_element_owner_fn(Some(|_, _| Some(1)));
        let committed = solve_first_fit(list, &mut scope);
        assert_eq!(reports.load(Ordering::SeqCst), 1);
        assert_eq!(committed, !cancel);
        assert_eq!(scope.stats().moves_evaluated(), 1);
        assert_eq!(scope.stats().score_calculations(), 1);
        assert_eq!(scope.stats().moves_applied(), u64::from(!cancel));
        let expected = if cancel { vec![] } else { vec![0] };
        assert_eq!(scope.working_solution().routes, [vec![], expected]);
        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        assert_eq!(trace.pulls.len(), 1);
        let dispositions = &trace.pulls[0].dispositions;
        assert!(dispositions.contains(&CandidateTraceDisposition::Evaluated));
        assert_eq!(
            dispositions.contains(&CandidateTraceDisposition::ForagerIgnored),
            cancel
        );
        assert_eq!(
            dispositions.contains(&CandidateTraceDisposition::Selected),
            !cancel
        );
        assert_eq!(
            dispositions.contains(&CandidateTraceDisposition::Applied),
            !cancel
        );
    }
}

#[test]
fn first_fit_cancelled_alternate_ignores_both_trials_but_exact_allowance_replays_original() {
    use solverforge_core::{ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::IncrementalUniConstraint;
    use std::sync::atomic::AtomicBool;

    static TERMINATE: AtomicBool = AtomicBool::new(false);
    for cancel in [false, true] {
        TERMINATE.store(false, Ordering::SeqCst);
        // Either insertion worsens the baseline equally. Signal cancellation only
        // while scoring the alternate, before first fit can replay the original.
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "Occupied route"),
            ImpactType::Penalty,
            source(
                (|p: &Plan| p.routes.as_slice()) as fn(&Plan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            move |p: &Plan, route: &Vec<usize>| {
                if p.routes[1] == [0] {
                    TERMINATE.store(cancel, Ordering::SeqCst);
                }
                !route.is_empty()
            },
            |_: &Vec<usize>| HardSoftScore::ONE_HARD,
            true,
        );
        let plan = Plan {
            allow_first_owner: true,
            ..Default::default()
        };
        let mut director = ScoreDirector::new(plan, (penalty,));
        let baseline = director.calculate_score();
        assert_eq!(baseline, HardSoftScore::of(0, 0));
        let mut scope = SolverScope::new_with_callback(director, (), Some(&TERMINATE), None);
        scope.set_current_score(baseline);
        scope.inphase_move_count_limit = Some(2);
        scope.inphase_score_calc_count_limit = Some(2);

        assert_eq!(solve_first_fit(generated_list(), &mut scope), !cancel);
        assert_eq!(scope.stats().moves_evaluated(), 2);
        assert_eq!(scope.stats().score_calculations(), 2);
        assert_eq!(scope.stats().moves_applied(), u64::from(!cancel));
        assert_eq!(
            scope.terminal_reason() == crate::SolverTerminalReason::Cancelled,
            cancel
        );
        let original = if cancel { vec![] } else { vec![0] };
        assert_eq!(scope.working_solution().routes, [original, vec![]]);
        let score = if cancel {
            baseline
        } else {
            HardSoftScore::of(-1, 0)
        };
        assert_eq!(scope.current_score(), Some(&score));
        assert_eq!(scope.score_director_mut().calculate_score(), score);

        let trace = scope.stats().snapshot().candidate_trace.unwrap();
        assert_eq!(trace.pulls.len(), 2);
        for (owner, pull) in trace.pulls.iter().enumerate() {
            assert_eq!(
                pull.identity,
                Some(CandidateTraceIdentity::logical_move(
                    0,
                    "visits",
                    "list_insertion",
                    [0, owner, 0]
                ))
            );
            let applied = !cancel && owner == 0;
            let dispositions = &pull.dispositions;
            assert!(dispositions.contains(&CandidateTraceDisposition::Evaluated));
            assert_eq!(
                dispositions.contains(&CandidateTraceDisposition::ForagerIgnored),
                !applied
            );
            assert_eq!(
                dispositions.contains(&CandidateTraceDisposition::Selected),
                applied
            );
            assert_eq!(
                dispositions.contains(&CandidateTraceDisposition::Applied),
                applied
            );
        }
    }
}

#[test]
fn first_fit_retries_blocked_generated_element_after_later_commit() {
    let list = generated_list().with_element_owner_fn(Some(|p, &element| {
        // Element zero is restricted to the pinned route until one is placed.
        Some(usize::from(element != 0 || p.routes[1].contains(&1)))
    }));
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let director = ScoreDirector::simple(Plan::default(), descriptor, |p, _| p.routes.len());
    let mut scope = SolverScope::new(director);
    assert!(solve_first_fit(list, &mut scope));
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
