//! Sequential-composite doability runs inside an explicit working preview.
//!
//! The working preview applies the left leg on the live director, propagates
//! shadows, checks the right leg, undoes the left leg, and restores score
//! state before it returns. No solution clone services a preview; pre/post
//! state is exact on every path, including a right leg whose legality reads
//! the previewed state.

use super::*;
use crate::heuristic::r#move::compound_scalar::ScalarEditLegality;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug)]
struct PreviewSolution {
    rows: Vec<Option<usize>>,
    clones: usize,
    score: Option<SoftScore>,
}

impl PlanningSolution for PreviewSolution {
    type Score = SoftScore;
    fn score(&self) -> Option<Self::Score> {
        self.score
    }
    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

static PREVIEW_SOLUTION_CLONES: AtomicUsize = AtomicUsize::new(0);

impl Clone for PreviewSolution {
    fn clone(&self) -> Self {
        PREVIEW_SOLUTION_CLONES.fetch_add(1, Ordering::SeqCst);
        Self {
            clones: self.clones + 1,
            rows: self.rows.clone(),
            score: self.score,
        }
    }
}

fn row_get(s: &PreviewSolution, idx: usize, _variable_index: usize) -> Option<usize> {
    s.rows.get(idx).copied().flatten()
}

fn row_set(s: &mut PreviewSolution, idx: usize, _variable_index: usize, v: Option<usize>) {
    if let Some(row) = s.rows.get_mut(idx) {
        *row = v;
    }
}

// Row 1 may hold value 2 only after row 0 vacated value 1.
fn two_needs_vacated_one(
    s: &PreviewSolution,
    _entity_index: usize,
    _variable_index: usize,
    value: Option<usize>,
) -> bool {
    value != Some(2) || s.rows.first().copied().flatten() != Some(1)
}

fn compound_edit(
    entity_index: usize,
    to_value: Option<usize>,
    legality: Option<ScalarEditLegality<PreviewSolution>>,
) -> CompoundScalarEdit<'static, PreviewSolution> {
    CompoundScalarEdit::static_edit(
        0,
        entity_index,
        0,
        "rows",
        to_value,
        row_get,
        row_set,
        legality,
    )
}

fn create_director(rows: Vec<Option<usize>>) -> ScoreDirector<PreviewSolution, ()> {
    let solution = PreviewSolution {
        rows,
        clones: 0,
        score: None,
    };
    let extractor = Box::new(EntityCollectionExtractor::new(
        "Row",
        "rows",
        |s: &PreviewSolution| &s.rows,
        |s: &mut PreviewSolution| &mut s.rows,
    ));
    let entity_desc = EntityDescriptor::new("Row", TypeId::of::<Option<usize>>(), "rows")
        .with_extractor(extractor);
    let descriptor = SolutionDescriptor::new("PreviewSolution", TypeId::of::<PreviewSolution>())
        .with_entity(entity_desc);
    ScoreDirector::simple(solution, descriptor, |s, _| s.rows.len())
}

fn composite(
    first: CompoundScalarMove<'static, PreviewSolution>,
    second: CompoundScalarMove<'static, PreviewSolution>,
) -> SequentialCompositeMove<PreviewSolution, CompoundScalarMove<'static, PreviewSolution>> {
    SequentialCompositeMove::new(
        first,
        second,
        0,
        smallvec::smallvec![0, 1],
        MoveTabuSignature::new(
            crate::heuristic::r#move::metadata::MoveTabuScope::new(0, "rows"),
            &[1],
            &[1],
        ),
    )
}

#[test]
fn working_preview_doability_needs_no_solution_clone_and_restores_exactly() {
    let mut director = create_director(vec![Some(1), Some(0)]);
    let left = CompoundScalarMove::new("free_one", vec![compound_edit(0, Some(0), None)]);
    let right = CompoundScalarMove::new(
        "claim_two",
        vec![compound_edit(1, Some(2), Some(two_needs_vacated_one))],
    );
    let mov = composite(left, right);

    assert!(
        mov.is_doable(&director),
        "the historic clone-out preview already proves the sequence legal"
    );
    let clones_after_clone_out = PREVIEW_SOLUTION_CLONES.load(Ordering::SeqCst);
    assert!(
        clones_after_clone_out >= 1,
        "RED: the clone-out preview services doability with a solution clone"
    );
    assert_eq!(
        director.working_solution().rows,
        vec![Some(1), Some(0)],
        "the clone-out preview must still restore the exact pre-state"
    );

    // RED anchor: the working preview must reach identical legality without
    // a clone. Trait method arrives next.
    PREVIEW_SOLUTION_CLONES.store(0, Ordering::SeqCst);
    let doable = mov.is_doable_with_working_preview(&mut director);
    assert!(doable);
    assert_eq!(
        PREVIEW_SOLUTION_CLONES.load(Ordering::SeqCst),
        0,
        "the working preview creates NO solution clones"
    );
    assert_eq!(
        director.working_solution().rows,
        vec![Some(1), Some(0)],
        "left undone and score state restored before the preview returns"
    );

    use crate::heuristic::selector::move_selector::MoveCandidateRef;
    let candidate = MoveCandidateRef::Borrowed(&mov);
    assert!(candidate.is_doable_with_working_preview(&mut director));
    assert_eq!(
        PREVIEW_SOLUTION_CLONES.load(Ordering::SeqCst),
        0,
        "candidate wrappers must preserve the live preview override"
    );
    let borrowed = &mov;
    assert!(Move::is_doable_with_working_preview(
        &borrowed,
        &mut director
    ));
    assert_eq!(
        PREVIEW_SOLUTION_CLONES.load(Ordering::SeqCst),
        0,
        "reference moves must preserve the live preview override"
    );
    assert_eq!(director.working_solution().rows, vec![Some(1), Some(0)]);
    let left = CompoundScalarMove::new("free_one", vec![compound_edit(0, Some(0), None)]);
    let right = CompoundScalarMove::new(
        "claim_two",
        vec![compound_edit(1, Some(2), Some(two_needs_vacated_one))],
    );
    let signature = mov.tabu_signature(&director);
    let candidate =
        MoveCandidateRef::Sequential(crate::heuristic::r#move::SequentialCompositeMoveRef::new(
            &left,
            &right,
            0,
            &[0, 1],
            "rows",
            &signature,
            false,
        ));
    assert!(candidate.is_doable_with_working_preview(&mut director));
    assert_eq!(PREVIEW_SOLUTION_CLONES.load(Ordering::SeqCst), 0);
    assert_eq!(director.working_solution().rows, vec![Some(1), Some(0)]);
    let left = CompoundScalarMove::new("change_other_row", vec![compound_edit(1, Some(1), None)]);
    let right = CompoundScalarMove::new(
        "blocked_two",
        vec![compound_edit(0, Some(2), Some(two_needs_vacated_one))],
    );
    let rejected =
        MoveCandidateRef::Sequential(crate::heuristic::r#move::SequentialCompositeMoveRef::new(
            &left,
            &right,
            0,
            &[0, 1],
            "rows",
            &signature,
            false,
        ));
    assert!(!rejected.is_doable_with_working_preview(&mut director));
    assert_eq!(PREVIEW_SOLUTION_CLONES.load(Ordering::SeqCst), 0);
    assert_eq!(director.working_solution().rows, vec![Some(1), Some(0)]);
}

fn assert_borrows_metadata<A, B>(source: &A, preview: &B)
where
    A: Director<crate::test_utils::NQueensSolution>,
    B: Director<crate::test_utils::NQueensSolution>,
{
    assert!(std::ptr::eq(
        source.solution_descriptor(),
        preview.solution_descriptor()
    ));
    let (expected, actual) = (source.constraint_metadata(), preview.constraint_metadata());
    assert_eq!(expected.len(), 1);
    assert_eq!(actual, expected);
    assert!(std::ptr::eq(
        expected[0].constraint_ref,
        actual[0].constraint_ref
    ));
    assert_eq!(source.entity_count(0), preview.entity_count(0));
    assert_eq!(source.total_entity_count(), preview.total_entity_count());
}

#[test]
fn nested_previews_borrow_the_descriptor_and_constraint_metadata() {
    use crate::heuristic::r#move::composite::SequentialPreviewDirector;
    use crate::test_utils::{
        create_nqueens_descriptor, get_queen_row, set_queen_row, NQueensSolution, Queen,
    };
    use solverforge_core::{ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::IncrementalUniConstraint;

    let row_cost = IncrementalUniConstraint::new(
        ConstraintRef::new("", "row cost"),
        ImpactType::Penalty,
        source(
            (|s: &NQueensSolution| s.queens.as_slice()) as fn(&NQueensSolution) -> &[Queen],
            ChangeSource::Descriptor(0),
        ),
        |_: &NQueensSolution, queen: &Queen| queen.row.is_some(),
        |queen: &Queen| SoftScore::of(queen.row.unwrap_or(0)),
        true,
    );
    let mut director = ScoreDirector::with_descriptor(
        NQueensSolution::with_rows(&[1, 2]),
        (row_cost,),
        create_nqueens_descriptor(),
        |s, _| s.queens.len(),
    );
    assert_eq!(director.calculate_score(), SoftScore::of(-3));

    let change =
        |entity, row| ChangeMove::new(entity, Some(row), get_queen_row, set_queen_row, 0, "row", 0);
    let mut preview = SequentialPreviewDirector::from_director(&director);
    assert_borrows_metadata(&director, &preview);
    change(0, 5).do_move(&mut preview);

    let mut nested = SequentialPreviewDirector::from_director(&preview);
    assert_borrows_metadata(&director, &nested);
    change(1, 7).do_move(&mut nested);

    // Each level sees the edits below it and leaves its source untouched.
    let rows = |s: &NQueensSolution| [0, 1].map(|entity| get_queen_row(s, entity, 0));
    assert_eq!(rows(nested.working_solution()), [Some(5), Some(7)]);
    assert_eq!(rows(preview.working_solution()), [Some(5), Some(2)]);
    assert_eq!(rows(director.working_solution()), [Some(1), Some(2)]);
    assert_eq!(director.calculate_score(), SoftScore::of(-3));
}
