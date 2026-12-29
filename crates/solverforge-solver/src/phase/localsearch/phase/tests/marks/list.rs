use super::{
    run_trial, source, ChangeSource, ConstraintRef, Director, ImpactType, IncrementalUniConstraint,
    MoveCandidateRef, PlanningSolution, ScoreDirector, SoftScore, TrialOutcome,
};
use crate::heuristic::r#move::{ListChangeMove, Move, SequentialCompositeMoveRef};
use crate::phase::localsearch::evaluation::controlled_trial;
use solverforge_core::domain::CascadePropagation;
use std::cell::Cell;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stop {
    owner: Option<usize>,
    index: Option<usize>,
    previous: Option<usize>,
    next: Option<usize>,
    finish: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Plan {
    routes: [Vec<usize>; 2],
    stops: [Stop; 6],
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    const HAS_CASCADING_SHADOWS: bool = true;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }

    fn update_all_shadows(&mut self) {
        self.stops.fill(Stop::default());
        for owner in 0..self.routes.len() {
            self.update_list_structure_shadows(0, owner);
        }
        CascadePropagation::refresh_all(self);
    }

    fn list_shadow_elements(&self, descriptor: usize, owner: usize) -> Option<(usize, &[usize])> {
        (descriptor == 0).then(|| (1, self.routes[owner].as_slice()))
    }

    fn clear_list_shadows(&mut self, id: usize) {
        self.stops[id] = Stop {
            finish: self.stops[id].finish,
            ..Stop::default()
        };
    }

    fn update_list_structure_shadows(&mut self, descriptor: usize, owner: usize) {
        assert_eq!(descriptor, 0);
        let route = &self.routes[owner];
        for (index, &id) in route.iter().enumerate() {
            let stop = &mut self.stops[id];
            stop.owner = Some(owner);
            stop.index = Some(index);
            stop.previous = index.checked_sub(1).map(|i| route[i]);
            stop.next = route.get(index + 1).copied();
        }
    }

    fn list_structure_unchanged(
        &self,
        id: usize,
        descriptor: usize,
        owner: usize,
        index: usize,
        previous: Option<usize>,
        next: Option<usize>,
    ) -> bool {
        let stop = &self.stops[id];
        descriptor == 0
            && stop.owner == Some(owner)
            && stop.index == Some(index)
            && stop.previous == previous
            && stop.next == next
    }

    fn cascading_element_count(&self) -> usize {
        self.stops.len()
    }
    fn cascading_assigned(&self, id: usize) -> bool {
        self.stops[id].owner.is_some()
    }
    fn cascading_next(&self, id: usize) -> Option<usize> {
        self.stops[id].next
    }
    fn cascading_unset(&self, id: usize) -> bool {
        self.stops[id].finish.is_none()
    }

    fn update_cascading_shadow<W: FnOnce(&Self)>(
        &mut self,
        id: usize,
        computable: bool,
        before_write: W,
    ) -> bool {
        let stop = &self.stops[id];
        let finish = computable.then(|| {
            let start = stop
                .previous
                .map_or(0, |prev| self.stops[prev].finish.unwrap());
            start + id as i64 + 1
        });
        if finish == stop.finish {
            return false;
        }
        before_write(self);
        self.stops[id].finish = finish;
        true
    }
}

fn routes(routes: [Vec<usize>; 2]) -> impl Director<Plan> {
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "Completion"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.stops.as_slice()) as fn(&Plan) -> &[Stop],
            ChangeSource::Descriptor(1),
        ),
        |_: &Plan, stop: &Stop| stop.owner.is_some(),
        |stop: &Stop| {
            SoftScore::of(
                stop.finish.unwrap() * (1 + stop.owner.unwrap() as i64)
                    + stop.index.unwrap() as i64,
            )
        },
        false,
    );
    ScoreDirector::new(
        Plan {
            routes,
            stops: Default::default(),
            score: None,
        },
        (penalty,),
    )
}

fn relocate(from: usize, index: usize, to: usize, position: usize) -> ListChangeMove<Plan, usize> {
    ListChangeMove::new(
        from,
        index,
        to,
        position,
        |p: &Plan, o| p.routes[o].len(),
        |p, o, i| p.routes[o].get(i).copied(),
        |p, o, i| Some(p.routes[o].remove(i)),
        |p, o, i, v| p.routes[o].insert(i, v),
        "stops",
        0,
    )
}

fn assert_restored(
    d: &impl Director<Plan>,
    root: &Plan,
    mark: &solverforge_scoring::DirectorScoreState<SoftScore>,
    cancel_at: Option<usize>,
) {
    assert_eq!(d.working_solution(), root, "poll {cancel_at:?}");
    assert_eq!(&d.snapshot_score_state(), mark, "poll {cancel_at:?}");
    assert_eq!(d.fresh_score(), mark.committed_score, "poll {cancel_at:?}");
}

#[test]
fn cancel_at_each_list_poll_restores_structure_cascade_and_next_trial() {
    let left = relocate(0, 0, 1, 0);
    // Position three only exists after the left preview has shifted the second route.
    let right = relocate(1, 3, 0, 0);
    let pair = MoveCandidateRef::Sequential(SequentialCompositeMoveRef::from_parts(
        &left,
        &right,
        0,
        &[0, 1],
        "stops",
        None,
        false,
    ));
    let next = relocate(1, 0, 0, 1);
    let trial_score = routes([vec![5, 1, 2], vec![0, 3, 4]]).calculate_score();
    let next_score = routes([vec![0, 3, 1, 2], vec![4, 5]]).calculate_score();
    let exercise = |cancel_at: Option<usize>| {
        let mut d = routes([vec![0, 1, 2], vec![3, 4, 5]]);
        let baseline = d.calculate_score();
        assert_eq!(baseline, SoftScore::of(-72));
        assert_eq!(trial_score, SoftScore::of(-63));
        assert_eq!(next_score, SoftScore::of(-62));
        assert!(!right.is_doable(&d));
        let root = d.working_solution().clone();
        let mark = d.snapshot_score_state();
        let polls = Cell::new(0);
        let outcome = controlled_trial(&pair, &mut d, baseline, &|| {
            polls.set(polls.get() + 1);
            Some(polls.get()) == cancel_at
        });
        if let Some(boundary) = cancel_at {
            assert_eq!(polls.get(), boundary);
            assert!(
                matches!(outcome, TrialOutcome::Interrupted { .. }),
                "poll {boundary}"
            );
        } else {
            assert!(matches!(outcome, TrialOutcome::Scored(score) if score == trial_score));
        }
        assert_restored(&d, &root, &mark, cancel_at);
        let result = run_trial(&MoveCandidateRef::Borrowed(&next), &mut d, baseline);
        assert!(
            matches!(result, TrialOutcome::Scored(score) if score == next_score),
            "poll {cancel_at:?}"
        );
        assert_restored(&d, &root, &mark, cancel_at);
        polls.get()
    };
    let observed = exercise(None);
    assert!(observed >= 5);
    for boundary in 1..=observed {
        exercise(Some(boundary));
    }
}
