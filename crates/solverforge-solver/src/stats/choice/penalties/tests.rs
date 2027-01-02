mod explanation;

use super::*;
use solverforge_core::score::SoftScore;
use solverforge_core::{ConstraintRef, ImpactType};
use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
use solverforge_scoring::{Director, IncrementalUniConstraint, ScoreDirector};

#[derive(Clone, Default)]
struct Plan<const CASCADE: bool> {
    selected: usize,
    flagged: [bool; 4],
    score: Option<SoftScore>,
}

impl<const CASCADE: bool> PlanningSolution for Plan<CASCADE> {
    type Score = SoftScore;
    const HAS_CASCADING_SHADOWS: bool = CASCADE;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }

    fn list_shadow_elements(&self, descriptor: usize, row: usize) -> Option<(usize, &[usize])> {
        match (descriptor, row) {
            (0, 0) => Some((1, &[3, 1])),
            (0, 1) => Some((1, &[0, 2])),
            _ => None,
        }
    }

    fn update_entity_shadows(&mut self, descriptor: usize, row: usize) {
        if (descriptor, row) == (0, 0) {
            self.flagged[3] = self.selected == 0;
            self.flagged[1] = self.selected == 1;
        }
    }

    fn update_all_shadows(&mut self) {
        self.update_entity_shadows(0, 0);
    }
}

#[test]
fn scalar_owner_commit_moves_direct_penalty_between_held_rows() {
    let constraint = IncrementalUniConstraint::new(
        ConstraintRef::new("", "Flagged"),
        ImpactType::Penalty,
        source(
            (|p: &Plan<false>| p.flagged.as_slice()) as fn(&Plan<false>) -> &[bool],
            ChangeSource::Descriptor(1),
        ),
        |_: &Plan<false>, flagged: &bool| *flagged,
        |_: &bool| SoftScore::of(1),
        false,
    );
    let mut director = ScoreDirector::new(Plan::<false>::default(), (constraint,));
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    let mut penalties = Penalties::default();
    let generation = NonZeroU64::MIN;
    penalties.refresh(generation, 1, |d, subset, rows| {
        director.penalized_rows(d, subset, rows)
    });
    assert!(penalties.active(1).unwrap().contains(&3));

    penalties.commit(Some(generation), |index| {
        index.changed_with_shadows(director.working_solution(), 0, 0, true);
    });
    director.before_variable_changed(0, 0);
    director.working_solution_mut().selected = 1;
    director.after_variable_changed(0, 0);
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    assert!(penalties.active(1).is_none());
    let visits = penalties.refresh(generation.checked_add(1).unwrap(), 1, |d, subset, rows| {
        assert_eq!(subset.unwrap(), [1, 3]);
        director.penalized_rows(d, subset, rows)
    });
    assert_eq!(visits, 2);
    let active = penalties.active(1).unwrap();
    assert_eq!(active.len(), 1);
    assert!(active.contains(&1));
}

#[test]
fn cascading_owner_commit_invalidates_rows_outside_the_held_slice() {
    let mut penalties = Penalties::default();
    let generation = NonZeroU64::MIN;
    penalties.refresh(generation, 1, |_, _, rows| {
        rows.push(2);
        4
    });
    penalties.commit(Some(generation), |index| {
        index.changed_with_shadows(&Plan::<true>::default(), 0, 0, true);
    });
    let visits = penalties.refresh(generation.checked_add(1).unwrap(), 1, |_, subset, rows| {
        assert!(subset.is_none());
        rows.push(0);
        4
    });
    assert_eq!(visits, 4);
    let active = penalties.active(1).unwrap();
    assert_eq!(active.len(), 1);
    assert!(active.contains(&0));
}
