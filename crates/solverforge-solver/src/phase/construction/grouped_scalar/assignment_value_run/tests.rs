use super::super::assignment_stream::ScalarAssignmentMoveCursor;
use super::super::assignment_value_index::assigned_value_sequence_index;
use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::heuristic::r#move::Move;
use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use crate::stats::choice::Ledger;
use solverforge_core::score::SoftScore;
use std::collections::BTreeSet;

const OWNERS: usize = 3;
const POSITIONS: usize = 5;

type Rows = Vec<Option<usize>>;
type Edits = Vec<(usize, Option<usize>)>;

#[derive(Clone, Debug)]
struct Plan {
    rows: Rows,
    positions: Vec<usize>,
    pinned: Option<usize>,
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;
    const HAS_PINNED_ENTITIES: bool = true;
    fn is_entity_pinned(&self, _: usize, row: usize) -> bool {
        self.pinned == Some(row)
    }
    fn score(&self) -> Option<SoftScore> {
        self.score
    }
    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

fn plan(rows: &[Option<usize>]) -> Plan {
    Plan {
        rows: rows.to_vec(),
        positions: (0..rows.len()).collect(),
        pinned: None,
        score: None,
    }
}

// Row one cannot belong to owner two.
fn domain(_: &Plan, row: usize, _: usize) -> &[usize] {
    if row == 1 {
        &[0, 1]
    } else {
        &[0, 1, 2]
    }
}

// Owner two cannot hold positions two and three together.
fn binding() -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.rows.len(),
        "owner",
        |plan, row, _| plan.rows[row],
        |plan, row, _, owner| plan.rows[row] = owner,
        ValueSource::EntitySlice {
            values_for_entity: domain,
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("runs", ScalarTarget::from_descriptor_index(0, "owner"))
            .with_sequence_key(|plan: &Plan, row, _| Some(plan.positions[row]))
            .with_assignment_rule(|plan: &Plan, left, x, right, y| {
                !(x == 2 && y == 2 && plan.positions[left] == 2 && plan.positions[right] == 3)
            });
    let ScalarGroupBindingKind::Assignment(binding) =
        bind_scalar_groups(vec![declaration], &[slot])
            .remove(0)
            .kind
    else {
        panic!("expected assignment binding");
    };
    binding
}

fn options(offset: usize) -> ScalarAssignmentMoveOptions {
    ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, offset)
}

// Drain the cursor, stopping once at poll `cancel`. Each move is checked and
// written to the plan; its edits and the complete written rows are returned.
fn drain(
    group: &ScalarAssignmentBinding<Plan>,
    plan: &mut Plan,
    opts: ScalarAssignmentMoveOptions,
    cancel: usize,
) -> (Vec<(Edits, Rows)>, usize) {
    let mut state = ScalarAssignmentState::new(group, plan);
    let before = state.index_snapshot();
    let index = assigned_value_sequence_index(&state, opts);
    let mut cursor = ValueRunGapSwapCursor::open(opts, true, &index);
    let base = plan.rows.to_vec();
    let mut moves = Vec::new();
    let mut polls = 0;
    let mut interrupted = false;
    loop {
        let candidate = cursor.next(&index, group, plan, &mut state, &mut || {
            polls += 1;
            polls == cancel
        });
        assert_eq!(state.index_snapshot(), before);
        if !interrupted && cancel != 0 && polls >= cancel {
            interrupted = true;
            if candidate.is_none() {
                continue;
            }
        }
        let Some(mov) = candidate else { break };
        assert!(mov.is_doable_on(plan));
        let edits: Edits = mov
            .edits()
            .iter()
            .map(|edit| (edit.entity_index, edit.to_value))
            .collect();
        for edit in mov.edits() {
            assert_ne!(edit.current_value(plan), edit.to_value);
            edit.set_value(plan, edit.to_value);
        }
        moves.push((edits, plan.rows.to_vec()));
        plan.rows.copy_from_slice(&base);
    }
    (moves, polls)
}

fn legal(rows: &[Option<usize>]) -> bool {
    rows[1] != Some(2) && !(rows[2] == Some(2) && rows[3] == Some(2))
}

fn contiguous(mask: u32) -> bool {
    let low = mask >> mask.trailing_zeros();
    low & (low + 1) == 0
}

// Choose both position sets as bit masks, without the cursor, index or overlay.
fn exhaustive(rows: &[Option<usize>], limit: u32) -> BTreeSet<Rows> {
    let held = |owner| {
        (0..POSITIONS)
            .filter(|&position| rows[position] == Some(owner))
            .fold(0u32, |mask, position| mask | (1 << position))
    };
    let mut results = BTreeSet::new();
    for target in 0..OWNERS {
        for source in (0..OWNERS).filter(|&source| source != target) {
            let (taken, offered) = (held(target), held(source));
            for fill in 1..1u32 << POSITIONS {
                let flanks = ((fill << 1) | (fill >> 1)) & !fill;
                if fill & !offered != 0
                    || !contiguous(fill)
                    || flanks.count_ones() != 2
                    || flanks & !taken != 0
                {
                    continue;
                }
                for give in 1..1u32 << POSITIONS {
                    let moved = fill.count_ones() + give.count_ones();
                    if give & !taken != 0
                        || !contiguous(give)
                        || moved > limit
                        || (moved > 2 && contiguous(fill | give))
                    {
                        continue;
                    }
                    let end: Rows = (0..POSITIONS)
                        .map(|position| {
                            if (fill >> position) & 1 == 1 {
                                Some(target)
                            } else if (give >> position) & 1 == 1 {
                                Some(source)
                            } else {
                                rows[position]
                            }
                        })
                        .collect();
                    if legal(&end) {
                        results.insert(end);
                    }
                }
            }
        }
    }
    results
}

#[test]
fn run_exchanges_match_exhaustive_enumeration_on_every_small_roster() {
    let group = binding();
    let mut shapes = BTreeSet::new();
    for code in 0..(OWNERS + 1).pow(POSITIONS as u32) {
        let rows: Rows = (0..POSITIONS)
            .map(|position| {
                (code / (OWNERS + 1).pow(position as u32) % (OWNERS + 1)).checked_sub(1)
            })
            .collect();
        if !legal(&rows) {
            continue;
        }
        let expected = exhaustive(&rows, 4);
        let mut plan = plan(&rows);
        for offset in [0, 1, 4] {
            let (moves, _) = drain(&group, &mut plan, options(offset), 0);
            let mut longest = 0;
            let mut actual = BTreeSet::new();
            for (edits, end) in moves {
                // Single-key exchanges keep their place ahead of longer ones.
                assert!(edits.len() > 2 || longest <= 2, "{rows:?}: {edits:?}");
                longest = longest.max(edits.len());
                let filled = edits.iter().filter(|edit| edit.1 == edits[0].1).count();
                shapes.insert((filled, edits.len() - filled));
                actual.insert(end);
            }
            assert_eq!(actual, expected, "rows={rows:?}, offset={offset}");
        }
    }
    assert_eq!(shapes, BTreeSet::from([(1, 1), (1, 2), (2, 1)]));
}

#[test]
fn unequal_run_exchange_reaches_the_stream_and_respects_pins() {
    let group = binding();
    let base = [Some(0), Some(1), Some(1), Some(0), Some(0)];
    let wanted = [Some(0), Some(0), Some(0), Some(0), Some(1)];
    for pinned in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
        let mut plan = plan(&base);
        plan.pinned = pinned;
        // A static stream never offers the exchange.
        let mut fixed = ScalarAssignmentMoveCursor::new(&group, &plan, options(0));
        while let Some(mov) = fixed.next_move_with_control(&group, &plan, &mut || false) {
            let mut end = base;
            for edit in mov.edits() {
                end[edit.entity_index] = edit.to_value;
            }
            assert_ne!(end, wanted);
        }

        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        work.protect_effects = true;
        work.learn_family = true;
        work.start_step();
        let mut stream = ScalarAssignmentMoveCursor::new(&group, &plan, options(0));
        let mut labels = Vec::new();
        while let Some(mov) = stream.pull_family(&group, &plan, &mut || false, &mut work) {
            assert!(mov.is_doable_on(&plan));
            let mut end = base;
            for edit in mov.edits() {
                assert_ne!(Some(edit.entity_index), pinned);
                end[edit.entity_index] = edit.to_value;
            }
            assert!(legal(&end));
            if end == wanted {
                labels.push(mov.telemetry_label());
            }
        }
        let expected: &[&str] = if matches!(pinned, Some(1 | 2 | 4)) {
            &[]
        } else {
            &["scalar_assignment_value_run_gap_swap"]
        };
        assert_eq!(labels, expected, "pinned={pinned:?}");
    }
}

#[test]
fn run_exchange_resumes_the_same_candidate_after_every_stop() {
    let group = binding();
    let mut plan = plan(&[Some(0), Some(1), Some(1), Some(0), Some(0), Some(0)]);
    let (baseline, polls) = drain(&group, &mut plan, options(0), 0);
    assert!(baseline.iter().any(|(edits, _)| edits.len() == 4));
    for cancel in 1..=polls {
        assert_eq!(drain(&group, &mut plan, options(0), cancel).0, baseline);
    }
}

#[test]
fn run_exchange_counts_both_stretches_against_the_rematch_limit() {
    let group = binding();
    let mut plan = plan(&[Some(0), Some(1), Some(1), Some(0), Some(0), Some(0)]);
    for (limit, expected) in [
        (2, vec![]),
        (3, vec![vec![4], vec![5]]),
        (4, vec![vec![4], vec![4, 5], vec![5]]),
    ] {
        let mut opts = options(0);
        opts.max_rematch_size = limit;
        let released: Vec<Vec<usize>> = drain(&group, &mut plan, opts, 0)
            .0
            .into_iter()
            .map(|(edits, _)| {
                assert_eq!(edits[..2], [(1, Some(0)), (2, Some(0))]);
                edits[2..].iter().map(|edit| edit.0).collect()
            })
            .collect();
        assert_eq!(released, expected, "limit={limit}");
    }
}

#[test]
fn single_key_exchange_keeps_adaptive_buckets_whole_and_static_subsets_reachable() {
    let group = binding();
    let mut roster = plan(&[Some(2), Some(0), Some(0), Some(2)]);
    roster.positions = vec![10, 11, 11, 12];
    let mut opts = options(0);
    opts.max_rematch_size = 3;
    // Row one cannot move to owner two. Static swaps may still move row two.
    let mut state = ScalarAssignmentState::new(&group, &roster);
    let index = assigned_value_sequence_index(&state, opts);
    let mut fixed = ValueRunGapSwapCursor::open(opts, false, &index);
    let mut ends = BTreeSet::new();
    while let Some(mov) = fixed.next(&index, &group, &roster, &mut state, &mut || false) {
        let mut end = roster.rows.to_vec();
        for edit in mov.edits() {
            end[edit.entity_index] = edit.to_value;
        }
        ends.insert(end);
    }
    assert_eq!(
        ends,
        BTreeSet::from([
            vec![Some(0), Some(0), Some(2), Some(2)],
            vec![Some(2), Some(0), Some(2), Some(0)],
        ])
    );
    assert!(drain(&group, &mut roster, opts, 0).0.is_empty());

    roster.rows = vec![Some(1), Some(0), Some(0), Some(1)];
    let ends: BTreeSet<_> = drain(&group, &mut roster, opts, 0)
        .0
        .into_iter()
        .map(|(_, end)| end)
        .collect();
    assert_eq!(
        ends,
        BTreeSet::from([
            vec![Some(0), Some(1), Some(1), Some(1)],
            vec![Some(1), Some(1), Some(1), Some(0)],
        ])
    );
    opts.max_rematch_size = 2;
    assert!(drain(&group, &mut roster, opts, 0).0.is_empty());
}

#[test]
fn pinned_member_prevents_single_key_exchange_at_dispatch() {
    let group = binding();
    let mut roster = plan(&[Some(1), Some(0), Some(0), Some(1)]);
    roster.positions = vec![10, 11, 11, 12];
    for pinned in [Some(1), Some(2)] {
        roster.pinned = pinned;
        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        work.protect_effects = true;
        work.learn_family = true;
        work.start_step();
        let mut stream = ScalarAssignmentMoveCursor::new(&group, &roster, options(0));
        while let Some(mov) = stream.pull_family(&group, &roster, &mut || false, &mut work) {
            assert_ne!(
                mov.telemetry_label(),
                "scalar_assignment_value_run_gap_swap"
            );
        }
    }
}

#[test]
fn run_exchange_moves_whole_buckets_only() {
    let group = binding();
    // Rows one and two share a position, and row one rejects owner two.
    for (target, expected) in [
        (
            1,
            vec![vec![(1, Some(1)), (2, Some(1)), (3, Some(1)), (5, Some(0))]],
        ),
        (2, vec![]),
    ] {
        let target = Some(target);
        let mut plan = plan(&[target, Some(0), Some(0), Some(0), target, target]);
        plan.positions = vec![10, 11, 11, 12, 13, 14];
        let moves: Vec<Edits> = drain(&group, &mut plan, options(0), 0)
            .0
            .into_iter()
            .map(|(edits, _)| edits)
            .collect();
        assert_eq!(moves, expected);
        let mut opts = options(0);
        opts.max_rematch_size = 3;
        // Three keys, but four rows across the two stretches.
        assert!(drain(&group, &mut plan, opts, 0).0.is_empty());
    }
}
