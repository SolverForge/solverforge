//! Sequential-composite doability runs inside an explicit working preview.
//!
//! The working preview applies the left leg on the live director, propagates
//! shadows, checks the right leg, undoes the left leg, and restores score
//! state before it returns. No solution clone services a preview; pre/post
//! state is exact on every path, including a right leg whose legality reads
//! the previewed state.

use super::*;
use crate::heuristic::r#move::compound_scalar::ScalarEditLegality;
use std::cell::Cell;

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

// Per thread, so tests running in parallel count only their own copies.
thread_local! {
    static PREVIEW_SOLUTION_CLONES: Cell<usize> = const { Cell::new(0) };
}

impl Clone for PreviewSolution {
    fn clone(&self) -> Self {
        PREVIEW_SOLUTION_CLONES.set(PREVIEW_SOLUTION_CLONES.get() + 1);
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
    let clones_after_clone_out = PREVIEW_SOLUTION_CLONES.get();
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
    PREVIEW_SOLUTION_CLONES.set(0);
    let doable = mov.is_doable_with_working_preview(&mut director);
    assert!(doable);
    assert_eq!(
        PREVIEW_SOLUTION_CLONES.get(),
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
        PREVIEW_SOLUTION_CLONES.get(),
        0,
        "candidate wrappers must preserve the live preview override"
    );
    let borrowed = &mov;
    assert!(Move::is_doable_with_working_preview(
        &borrowed,
        &mut director
    ));
    assert_eq!(
        PREVIEW_SOLUTION_CLONES.get(),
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
    assert_eq!(PREVIEW_SOLUTION_CLONES.get(), 0);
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
    assert_eq!(PREVIEW_SOLUTION_CLONES.get(), 0);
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

type Leaf = CompoundScalarMove<'static, PreviewSolution>;

/// A move that nests pairs of itself, as the runtime's move union does.
#[derive(Debug)]
enum NestedMove {
    Leaf(Leaf),
    Pair(SequentialCompositeMove<PreviewSolution, NestedMove>),
}

enum NestedUndo {
    Leaf(<Leaf as Move<PreviewSolution>>::Undo),
    Pair(Box<(NestedUndo, NestedUndo)>),
}

impl Move<PreviewSolution> for NestedMove {
    type Undo = NestedUndo;

    fn is_doable<D: Director<PreviewSolution>>(&self, d: &D) -> bool {
        match self {
            Self::Leaf(mov) => mov.is_doable(d),
            Self::Pair(mov) => mov.is_doable(d),
        }
    }

    fn is_doable_with_working_preview<D: Director<PreviewSolution>>(&self, d: &mut D) -> bool {
        match self {
            Self::Leaf(mov) => mov.is_doable_with_working_preview(d),
            Self::Pair(mov) => mov.is_doable_with_working_preview(d),
        }
    }

    fn do_move<D: Director<PreviewSolution>>(&self, d: &mut D) -> NestedUndo {
        match self {
            Self::Leaf(mov) => NestedUndo::Leaf(mov.do_move(d)),
            Self::Pair(mov) => NestedUndo::Pair(Box::new(mov.do_move(d))),
        }
    }

    fn undo_move<D: Director<PreviewSolution>>(&self, d: &mut D, undo: NestedUndo) {
        match (self, undo) {
            (Self::Leaf(mov), NestedUndo::Leaf(undo)) => mov.undo_move(d, undo),
            (Self::Pair(mov), NestedUndo::Pair(undo)) => mov.undo_move(d, *undo),
            _ => unreachable!("undo shape must match move shape"),
        }
    }

    fn descriptor_index(&self) -> usize {
        0
    }

    fn entity_indices(&self) -> &[usize] {
        &[0, 1]
    }

    fn variable_name(&self) -> &str {
        "rows"
    }

    fn tabu_signature<D: Director<PreviewSolution>>(
        &self,
        d: &D,
    ) -> std::borrow::Cow<'_, MoveTabuSignature> {
        match self {
            Self::Leaf(mov) => mov.tabu_signature(d),
            Self::Pair(mov) => mov.tabu_signature(d),
        }
    }
}

// Four edits whose legality depends on what ran before them: `1 -> 2` needs
// row 0 to have left value 1, and an edit that changes nothing is rejected.
const EDITS: [(usize, usize); 4] = [(0, 0), (0, 1), (1, 2), (1, 0)];

fn leaf(edit: usize) -> NestedMove {
    let (row, value) = EDITS[edit];
    let edit = compound_edit(row, Some(value), Some(two_needs_vacated_one));
    NestedMove::Leaf(CompoundScalarMove::new("edit", vec![edit]))
}

fn pair(first: NestedMove, second: NestedMove) -> NestedMove {
    NestedMove::Pair(SequentialCompositeMove::new(
        first,
        second,
        0,
        smallvec::smallvec![0, 1],
        None::<MoveTabuSignature>,
    ))
}

// Every way to nest four moves in order.
fn nestings([a, b, c, d]: [usize; 4]) -> [NestedMove; 5] {
    let l = leaf;
    [
        pair(pair(pair(l(a), l(b)), l(c)), l(d)),
        pair(pair(l(a), pair(l(b), l(c))), l(d)),
        pair(pair(l(a), l(b)), pair(l(c), l(d))),
        pair(l(a), pair(pair(l(b), l(c)), l(d))),
        pair(l(a), pair(l(b), pair(l(c), l(d)))),
    ]
}

// The reference verdict: a fresh copy for every pair at every depth.
fn doable_on_fresh_copies<D: Director<PreviewSolution>>(mov: &NestedMove, d: &D) -> bool {
    use crate::heuristic::r#move::composite::SequentialPreviewDirector;
    let NestedMove::Pair(pair) = mov else {
        return mov.is_doable(d);
    };
    let [first, second] = pair.children();
    if !doable_on_fresh_copies(first, d) {
        return false;
    }
    let mut preview = SequentialPreviewDirector::from_director(d);
    first.do_move(&mut preview);
    doable_on_fresh_copies(second, &preview)
}

fn copies_during(check: impl FnOnce() -> bool) -> (bool, usize) {
    PREVIEW_SOLUTION_CLONES.set(0);
    let doable = check();
    (doable, PREVIEW_SOLUTION_CLONES.get())
}

fn first_leaf(mov: &NestedMove) -> &Leaf {
    match mov {
        NestedMove::Leaf(leaf) => leaf,
        NestedMove::Pair(pair) => first_leaf(&pair.children()[0]),
    }
}

// A check copies the solution when it applies its first edit, and never again.
fn assert_one_copy(mov: &NestedMove, director: &mut ScoreDirector<PreviewSolution, ()>) -> bool {
    let before = director.working_solution().rows.clone();
    let expected = doable_on_fresh_copies(mov, director);
    let copies = usize::from(first_leaf(mov).is_doable(director));
    let NestedMove::Pair(pair) = mov else {
        panic!("expected a pair");
    };
    let [first, second] = pair.children();
    let lent = crate::heuristic::r#move::SequentialCompositeMoveRef::from_parts(
        first,
        second,
        0,
        &[0, 1],
        "rows",
        None,
        false,
    );

    assert_eq!(
        copies_during(|| mov.is_doable(director)),
        (expected, copies),
        "owned: {mov:?}"
    );
    assert_eq!(
        copies_during(|| lent.is_doable(director)),
        (expected, copies),
        "lent: {mov:?}"
    );
    assert_eq!(director.working_solution().rows, before);
    assert_eq!(
        copies_during(|| mov.is_doable_with_working_preview(director)),
        (expected, 0),
        "live: {mov:?}"
    );
    assert_eq!(
        director.working_solution().rows,
        before,
        "every nested check restores the state it ran on"
    );
    expected
}

#[test]
fn nested_doability_copies_the_solution_once_at_any_depth() {
    let mut director = create_director(vec![Some(1), Some(0)]);
    assert!(assert_one_copy(&pair(leaf(0), leaf(2)), &mut director));

    let (mut legal, mut illegal) = (0, 0);
    for code in 0..EDITS.len().pow(4) {
        let edits = [code % 4, code / 4 % 4, code / 16 % 4, code / 64];
        for mov in nestings(edits) {
            if assert_one_copy(&mov, &mut director) {
                legal += 1;
            } else {
                illegal += 1;
            }
        }
    }
    assert!(legal > 0 && illegal > 0, "both verdicts must be exercised");
}

#[test]
fn an_illegal_inner_right_child_rejects_every_nesting() {
    let mut director = create_director(vec![Some(1), Some(3)]);
    for mov in nestings([0, 2, 3, 2]) {
        assert!(assert_one_copy(&mov, &mut director));
    }
    // Row 0 leaves value 1 and returns to it, so the last edit is illegal; it
    // would be legal if the third edit were missing from the preview.
    for mov in nestings([0, 3, 1, 2]) {
        assert!(!assert_one_copy(&mov, &mut director));
    }
    // The illegal edit is the right child of the inner left pair.
    let mov = pair(pair(leaf(3), leaf(2)), leaf(0));
    assert!(!assert_one_copy(&mov, &mut director));
}
