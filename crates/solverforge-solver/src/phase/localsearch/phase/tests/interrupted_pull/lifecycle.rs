use super::*;
use crate::heuristic::r#move::ChangeMove;
use crate::heuristic::selector::move_selector::CandidateStore;
use crate::manager::solver_manager::manager::{Solvable, SolverManager};
use crate::manager::{SolverEvent, SolverTerminalReason};
use crate::stats::{
    CandidateTraceDisposition as Disposition, CandidateTraceExecutionPolicy, CandidateTraceHeader,
    CandidateTracePhasePlan, QualifiedCandidateTraceRunProvenance,
};
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::api::constraint_set::IncrementalConstraint;
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};

static MANAGER: SolverManager<Plan> = SolverManager::new();

#[derive(Clone, Debug)]
struct Plan {
    workers: usize,
    rows: [Option<i64>; 1],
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

fn constraints(_: &Plan) -> (impl IncrementalConstraint<Plan, SoftScore>,) {
    (IncrementalUniConstraint::new(
        ConstraintRef::new("", "Cost"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.rows.as_slice()) as fn(&Plan) -> &[Option<i64>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, _: &Option<i64>| true,
        |v: &Option<i64>| SoftScore::of(v.unwrap()),
        false,
    ),)
}

// Three equal lanes make the next decision distinguish both a lost second
// turn and a four-slot window that advanced through its discarded suffix.
struct Lanes;
struct Cursor {
    scheduler: UnionScheduler<'static>,
    store: CandidateStore<Plan, ChangeMove<Plan, i64>>,
}
type Edit = ChangeMove<Plan, i64>;
impl MoveCursorSource<Plan, Edit> for Lanes {
    type Resources = ();
    type Cursor<'a> = Cursor;
    fn adaptive_search(&self) -> bool {
        true
    }
    fn choice_layout(&self) -> Vec<Vec<usize>> {
        vec![vec![0; 3]]
    }
    fn open_cursor<D: Director<Plan>>(
        &mut self,
        _: &mut (),
        _: &D,
        context: MoveStreamContext,
    ) -> Cursor {
        Cursor {
            scheduler: UnionScheduler::new(
                3,
                solverforge_config::UnionSelectionOrder::StratifiedRandom,
                context,
                vec![1; 3],
            ),
            store: CandidateStore::new(),
        }
    }
}
impl ResourceMoveCursor<Plan, Edit, ()> for Cursor {
    type View<'v> = MoveCandidateRef<'v, Plan, Edit>;
    fn next_candidate_with_resources<D: Director<Plan>>(
        &mut self,
        _: &mut D,
        _: &mut (),
    ) -> Option<CandidateId> {
        unreachable!()
    }
    fn pull_observed<D: Director<Plan>>(
        &mut self,
        _: &mut D,
        _: &mut (),
        work: &mut impl Observe,
    ) -> Option<CandidateId> {
        self.scheduler.activate(0, work.ledger().unwrap());
        self.scheduler
            .next_observed(3, 0, work, |lane, scan| {
                scan.meter().unwrap().probes += 1;
                Some(self.store.push(ChangeMove::new(
                    0,
                    Some(lane as i64 + 1),
                    |p, _, _| p.rows[0],
                    |p, _, _, v| p.rows[0] = v,
                    0,
                    "cost",
                    0,
                )))
            })
            .map(|(_, id)| id)
    }
    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, Plan, Edit>> {
        self.store.candidate(id)
    }
    fn take_candidate(&mut self, id: CandidateId) -> Edit {
        self.store.take_candidate(id)
    }
    fn apply_owned_candidate<D: Director<Plan>>(&mut self, id: CandidateId, director: &mut D) {
        self.take_candidate(id).do_move(director);
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
    fn selector_index(&self, _: CandidateId) -> Option<usize> {
        None
    }
}

#[derive(Debug)]
struct PauseOnce(Option<usize>);
impl Acceptor<Plan> for PauseOnce {
    fn is_accepted(
        &mut self,
        _: &SoftScore,
        _: &SoftScore,
        _: Option<&crate::heuristic::r#move::MoveTabuSignature>,
    ) -> bool {
        if let Some(id) = self.0.take() {
            MANAGER.pause(id).unwrap();
            return false;
        }
        true
    }
}

impl Solvable for Plan {
    fn solve(
        self,
        runtime: SolverRuntime<Self>,
        _: Option<QualifiedCandidateTraceRunProvenance>,
    ) -> crate::RuntimeBuildResult<()> {
        let policy = match self.workers {
            1 => EvaluationPolicy::Sequential,
            n => EvaluationPolicy::Fixed(n),
        };
        let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
        let penalties = constraints(&self);
        let director =
            ScoreDirector::with_replicas(self, penalties, constraints, &descriptor, |p, _| {
                p.rows.len()
            });
        let mut scope = SolverScope::new(director)
            .with_runtime(Some(runtime))
            .with_seed(7);
        scope.enable_candidate_trace(
            CandidateTraceHeader::new(
                "pause".to_string(),
                CandidateTraceExecutionPolicy::known(
                    "test",
                    std::iter::empty::<(String, String)>(),
                ),
                CandidateTracePhasePlan::known(
                    "local-search",
                    std::iter::empty::<(String, String)>(),
                    Vec::new(),
                ),
                None,
            ),
            8,
        );
        scope.initialize_working_solution_as_best();
        solve_local_search_with_resources(
            &mut Lanes,
            &mut (),
            &mut PauseOnce(Some(runtime.job_id())),
            &mut AcceptedCountForager::new(1, false),
            Some(1),
            policy,
            &mut scope,
        );
        runtime.emit_completed(
            scope.score_director().clone_working_solution(),
            scope.current_score().copied(),
            scope.best_score().copied().unwrap(),
            scope.stats().snapshot(),
            SolverTerminalReason::Completed,
        );
        Ok(())
    }
}

fn paused_search(workers: usize) -> WorkReport {
    let (id, mut events) = MANAGER
        .solve(Plan {
            workers,
            rows: [Some(9)],
            score: None,
        })
        .unwrap();
    assert!(matches!(
        events.blocking_recv().unwrap(),
        SolverEvent::PauseRequested { .. }
    ));
    let paused = match events.blocking_recv().unwrap() {
        SolverEvent::Paused { metadata } => metadata,
        other => panic!("expected pause, got {other:?}"),
    };
    let revision = paused.snapshot_revision.unwrap();
    let snapshot = MANAGER.get_snapshot(id, Some(revision)).unwrap();
    let prefix = MANAGER
        .get_telemetry_detail(id)
        .unwrap()
        .candidate_trace
        .unwrap();
    MANAGER.resume(id).unwrap();
    match events.blocking_recv().unwrap() {
        SolverEvent::Resumed { metadata } => assert_eq!(metadata.snapshot_revision, Some(revision)),
        other => panic!("expected resume, got {other:?}"),
    }
    assert_eq!(snapshot.solution.rows, [Some(9)]);
    assert_eq!(snapshot.solution.score, Some(SoftScore::of(-9)));
    let stats = paused.telemetry;
    let width = workers as u64;
    assert_eq!(
        (stats.step_count, stats.moves_accepted, stats.moves_applied),
        (0, 0, 0)
    );
    assert_eq!(
        (
            stats.moves_generated,
            stats.moves_evaluated,
            stats.moves_speculative
        ),
        (width.max(2), 1, width - 1)
    );
    assert_eq!(stats.score_calculations, 2 + width);
    assert_eq!(prefix.pulls.len(), workers.max(2));
    assert_eq!(
        prefix.pulls[0].dispositions,
        [Disposition::Evaluated, Disposition::AcceptorRejected]
    );
    assert_eq!(
        prefix.pulls[1].dispositions,
        [Disposition::InterruptedBeforeEvaluation]
    );
    for pull in &prefix.pulls[2..] {
        assert_eq!(pull.dispositions, [Disposition::DiscardedSpeculative]);
    }
    let (stats, solution) = loop {
        match events.blocking_recv().unwrap() {
            SolverEvent::BestSolution { .. } | SolverEvent::Progress { .. } => continue,
            SolverEvent::Completed { metadata, solution } => break (metadata.telemetry, solution),
            other => panic!("expected completion, got {other:?}"),
        }
    };
    let mut trace = MANAGER
        .get_telemetry_detail(id)
        .unwrap()
        .candidate_trace
        .unwrap();
    MANAGER.delete(id).unwrap();
    assert_eq!(
        (stats.step_count, stats.moves_accepted, stats.moves_applied),
        (1, 1, 1)
    );
    assert_eq!(
        (stats.moves_evaluated, stats.moves_speculative),
        (2, 2 * (width - 1))
    );
    assert_eq!(stats.score_calculations, 2 + 2 * width);
    assert_eq!(trace.pulls[..prefix.pulls.len()], prefix.pulls);
    let resumed = &trace.pulls[prefix.pulls.len()..];
    assert_eq!(resumed.len(), workers);
    assert_eq!(
        resumed[0].dispositions,
        [
            Disposition::Evaluated,
            Disposition::Selected,
            Disposition::Applied
        ]
    );
    for pull in &resumed[1..] {
        assert_eq!(pull.dispositions, [Disposition::DiscardedSpeculative]);
    }
    let report = trace.choices.pop().unwrap();
    let [(0, first, 1, true, Trial::Reject), (0, requested, 1, true, Trial::Unscored), (0, winner, 1, true, Trial::Retain(0))] =
        report.consumed[..]
    else {
        panic!("unexpected turns: {:?}", report.consumed)
    };
    assert!(first != requested && requested != winner && first != winner);
    let value = winner as i64 + 1;
    assert_eq!(solution.rows, [Some(value)]);
    assert_eq!(solution.score, Some(SoftScore::of(-value)));
    let lanes = &report.nodes[0];
    assert_eq!(lanes[winner].committed, 1);
    for (index, lane) in lanes.iter().enumerate() {
        assert_eq!((lane.attempts, lane.work.probes), (1, 1));
        assert_eq!(lane.work.scores, u128::from(index != requested));
        assert_eq!(lane.speculative_work.probes, u128::from(lane.speculative));
        let discarded =
            u128::from(lane.speculative) + u128::from(index == requested && workers > 1);
        assert_eq!(lane.speculative_work.scores, discarded);
        assert_eq!(lane.speculative_work.undos, discarded);
    }
    assert_eq!(
        lanes.iter().map(|lane| lane.speculative).sum::<u64>(),
        width.saturating_sub(2) + width - 1
    );
    assert_eq!(
        lanes
            .iter()
            .map(|lane| lane.speculative_work.scores)
            .sum::<u128>(),
        u128::from(stats.moves_speculative)
    );
    report
}

#[test]
fn manager_pause_between_ordered_decisions_resumes_on_the_next_lane() {
    let serial = paused_search(1);
    for width in [2, 4] {
        let mut parallel = paused_search(width);
        for lane in &mut parallel.nodes[0] {
            lane.speculative = 0;
            lane.speculative_work = Default::default();
        }
        assert_eq!(parallel, serial);
    }
}
