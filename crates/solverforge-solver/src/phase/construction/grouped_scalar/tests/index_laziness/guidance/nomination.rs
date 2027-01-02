//! Follow one penalty from its explanation to the edit a guided walk tries
//! first. An equal score without a typed link must not change the order.
use super::*;
use solverforge_scoring::stream::collector::{collect_vec, CollectedVec};
use solverforge_scoring::ConstraintSet;
use std::collections::BTreeSet;

type Page = (Option<usize>, usize);
type Edit = (usize, Option<usize>);

// Page 0 is pinned history. Page 1 is free and sits in the gap of file 1.
// Pages 3 and 4 must stay allocated.
const PAGES: [Page; 5] = [
    (Some(1), 43),
    (None, 44),
    (Some(1), 45),
    (Some(0), 50),
    (Some(0), 51),
];

fn may_hold(row: usize, file: Option<usize>) -> bool {
    file.is_some() || row < 3
}

#[derive(Debug, PartialEq)]
struct Nomination {
    rows: Vec<usize>,
    run: Option<usize>,
    // The first edit that allocates the free page, and its score.
    fill: (Edit, i64),
    // The first edit that moves one allocated page, and its score.
    retarget: (Edit, i64),
}

/// Drain the group without guidance, then with it.
fn walk(penalty: impl ConstraintSet<Disk, SoftScore>, explained: &[usize]) -> [Nomination; 2] {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Page",
        |disk: &Disk| disk.pages.len(),
        "file",
        |disk, row, _| disk.pages[row].0,
        |disk, row, _, value| disk.pages[row].0 = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("storage", ScalarTarget::from_descriptor_index(0, "file"))
                .with_required_entity(|_: &Disk, row| !may_hold(row, None))
                .with_sequence_key(|disk: &Disk, row, _| Some(disk.pages[row].1)),
        ],
        &[slot],
    );
    let mut director = ScoreDirector::new(
        Disk {
            pages: PAGES.into(),
            score: None,
        },
        penalty,
    );
    assert_eq!(director.calculate_score(), SoftScore::of(-1));
    let analyses = director.constraint_analyses();
    assert_eq!(analyses.len(), 1);
    assert_eq!(analyses[0].matches.len(), 1);
    let mut blamed = analyses[0].matches[0]
        .justification
        .entities
        .iter()
        .map(|entity| entity.display.clone())
        .collect::<Vec<_>>();
    blamed.sort();
    let expected = explained
        .iter()
        .map(|&row| format!("{:?}", PAGES[row]))
        .collect::<Vec<_>>();
    assert_eq!(blamed, expected);

    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(4096), false);
    [false, true].map(|guided| {
        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        work.learn_family = guided;
        work.protect_effects = guided;
        let mut cursor = selector.open_group(
            &groups,
            &mut None,
            &director,
            MoveStreamContext::default().at_generation(0),
        );
        let mut reached = BTreeSet::new();
        let mut fill: Option<(Edit, i64)> = None;
        let mut retarget: Option<(Edit, i64)> = None;
        loop {
            let id = cursor.pull_group(
                director.working_solution(),
                &mut || false,
                &mut work,
                |d, subset, rows| director.penalized_rows(d, subset, rows),
                |d, members| director.penalized_sequences(d, members),
            );
            work.attempt(0, 0, id.is_some(), false);
            work.consume(0, Trial::Unscored);
            let Some(id) = id else { break };
            let candidate = cursor.take_candidate(id);
            let mut edits = candidate
                .edits()
                .iter()
                .map(|edit| (edit.entity_index, edit.to_value))
                .collect::<Vec<Edit>>();
            edits.sort_unstable();
            let undo = candidate.do_move(&mut director);
            let score = director.calculate_score().score();
            assert_eq!(director.working_solution().pages[0], PAGES[0]);
            candidate.undo_move(&mut director, undo);
            assert_eq!(director.working_solution().pages, PAGES);
            match edits[..] {
                [edit @ (1, Some(_))] => {
                    fill.get_or_insert((edit, score));
                }
                [edit @ (_, Some(_))] => {
                    retarget.get_or_insert((edit, score));
                }
                _ => {}
            }
            reached.insert(edits);
        }

        // Derive the small neighborhood from the pages, not from the cursor.
        for (row, &(file, _)) in PAGES.iter().enumerate().skip(1) {
            for to in [None, Some(0), Some(1)] {
                if to != file && may_hold(row, to) {
                    let edit = [(row, to)];
                    assert!(reached.contains(&edit[..]), "{guided}: {edit:?}");
                }
            }
            for (other, &(held, _)) in PAGES.iter().enumerate().skip(row + 1) {
                if held != file && may_hold(row, held) && may_hold(other, file) {
                    let edits = [(row, held), (other, file)];
                    assert!(reached.contains(&edits[..]), "{guided}: {edits:?}");
                }
            }
        }

        let rows = work
            .penalties
            .active(0)
            .map(|rows| rows.iter().copied().collect())
            .unwrap_or_default();
        let state = cursor.into_pooled_assignment().unwrap().unwrap();
        assert_eq!(state.guide_penalties, guided);
        Nomination {
            rows,
            run: state.sequence_target,
            fill: fill.expect("the free page is reachable"),
            retarget: retarget.expect("an allocated page is reachable"),
        }
    })
}

#[test]
fn penalty_nominates_its_exact_row_or_run_and_no_link_keeps_the_ordinary_walk() {
    let pages = || {
        ConstraintFactory::<Disk, SoftScore>::new().for_each(source(
            (|disk: &Disk| disk.pages.as_slice()) as fn(&Disk) -> &[Page],
            ChangeSource::Descriptor(0),
        ))
    };
    let ordinary = |fill, retarget| Nomination {
        rows: vec![],
        run: None,
        fill: ((1, Some(0)), fill),
        retarget: ((3, Some(1)), retarget),
    };

    // A match on one page nominates that page and claims no run.
    let worn = pages()
        .filter(|page: &Page| *page == (Some(0), 51))
        .penalize(SoftScore::of(1))
        .named("Worn sector");
    let [control, guided] = walk((worn,), &[4]);
    assert_eq!(control, ordinary(-1, -1));
    assert_eq!(
        guided,
        Nomination {
            rows: vec![4],
            retarget: ((4, Some(1)), 0),
            ..ordinary(-1, -1)
        }
    );

    // A typed run nominates file 1, pinned history included, and no page.
    let typed = pages()
        .group_by(
            |page: &Page| page.0,
            consecutive_runs(|page: &Page| page.1 as i64),
        )
        .penalize(|_: &Option<usize>, runs: &Runs| SoftScore::of(i64::from(runs.len() > 1)))
        .named("Fragmentation");
    let [control, guided] = walk((typed,), &[0, 2]);
    assert_eq!(control, ordinary(-2, -1));
    assert_eq!(
        guided,
        Nomination {
            rows: vec![],
            run: Some(1),
            fill: ((1, Some(1)), 0),
            retarget: ((2, Some(0)), -1),
        }
    );

    // The same score and explanation, but the collector exposes no points.
    let untyped = pages()
        .group_by(|page: &Page| page.0, collect_vec(|page: &Page| page.1))
        .penalize(|_: &Option<usize>, sectors: &CollectedVec<usize>| {
            let mut sectors = sectors.iter().copied().collect::<Vec<_>>();
            sectors.sort_unstable();
            SoftScore::of(i64::from(sectors.windows(2).any(|w| w[1] > w[0] + 1)))
        })
        .named("Untyped fragmentation");
    for nomination in walk((untyped,), &[0, 2]) {
        assert_eq!(nomination, ordinary(-2, -1));
    }
}
