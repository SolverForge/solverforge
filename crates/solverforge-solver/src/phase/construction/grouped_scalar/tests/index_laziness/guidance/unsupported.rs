use super::*;
use crate::heuristic::r#move::Move;
use solverforge_scoring::stream::{collector::count, ConstraintFactory};

static ID_READS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug)]
struct Rows;

impl solverforge_scoring::stream::collection_extract::CollectionExtract<Plan> for Rows {
    type Item = Option<usize>;

    fn extract<'s>(&self, plan: &'s Plan) -> &'s [Self::Item] {
        &plan.values
    }

    fn change_source(&self) -> ChangeSource {
        ChangeSource::Descriptor(0)
    }

    fn planning_id(&self, _: &Self::Item) -> Option<String> {
        ID_READS.fetch_add(1, Ordering::Relaxed);
        None
    }
}

#[test]
fn unsupported_constraint_still_searches() {
    let penalty = ConstraintFactory::<Plan, SoftScore>::new()
        .for_each(Rows)
        .group_by(|value: &Option<usize>| *value, count())
        .penalize(|_: &Option<usize>, size: &usize| SoftScore::of(size.saturating_sub(1) as i64))
        .named("Duplicate values");
    let mut director = ScoreDirector::new(
        Plan {
            values: vec![Some(0); 3],
            score: None,
        },
        (penalty,),
    );
    assert_eq!(director.calculate_score(), SoftScore::of(-2));
    // Calibrate against the cold path: only explanation reads planning IDs.
    assert_eq!(ID_READS.load(Ordering::Relaxed), 0);
    let analyses = director.constraint_analyses();
    assert_eq!(analyses[0].matches.len(), 1);
    assert_eq!(analyses[0].matches[0].justification.entities.len(), 3);
    assert_eq!(ID_READS.swap(0, Ordering::Relaxed), 3);

    let groups = [row_group()];
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(8), false);
    let mut cursor = selector.open_group(
        &groups,
        &mut None,
        &director,
        MoveStreamContext::default().at_generation(0),
    );
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    work.protect_effects = true;
    work.learn_family = true;
    let mut queries = 0;
    let id = cursor
        .pull_group(
            director.working_solution(),
            &mut || false,
            &mut work,
            |descriptor, subset, rows| {
                queries += 1;
                assert_eq!(descriptor, 0);
                let reads = director.penalized_rows(descriptor, subset, rows);
                assert!(rows.is_empty());
                reads
            },
            |_, _| unreachable!(),
        )
        .expect("ordinary discovery remains reachable");
    assert_eq!(queries, 1);
    assert!(work.penalties.active(0).is_none());
    assert_eq!(ID_READS.load(Ordering::Relaxed), 0);
    // A compound proposal can precede the ordinary reassignment.
    let mut id = id;
    while cursor.candidate(id).unwrap().entity_indices().len() != 1 {
        assert!(cursor.release_candidate(id));
        id = cursor
            .pull_group(
                director.working_solution(),
                &mut || false,
                &mut work,
                |_, _, _| panic!("repeated penalty query"),
                |_, _| unreachable!(),
            )
            .expect("ordinary reassignment remains reachable");
    }
    let candidate = cursor.take_candidate(id);
    let [edit] = candidate.edits() else { panic!() };
    assert_eq!((edit.descriptor_index, edit.to_value), (0, Some(1)));
    let undo = candidate.do_move(&mut director);
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    candidate.undo_move(&mut director, undo);
    assert_eq!(director.working_solution().values, [Some(0); 3]);
    assert_eq!(director.calculate_score(), SoftScore::of(-2));
    assert_eq!(ID_READS.load(Ordering::Relaxed), 0);
}
