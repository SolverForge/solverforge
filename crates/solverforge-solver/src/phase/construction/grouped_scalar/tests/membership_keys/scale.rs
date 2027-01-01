use super::super::super::assignment_stream::{ResumeScratch, ScalarAssignmentMoveCursor};
use super::*;

const ROWS: usize = 1025;
static KEYS: AtomicUsize = AtomicUsize::new(0);
static EDGES: AtomicUsize = AtomicUsize::new(0);

fn sequence_group<const GLOBAL: bool>() -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.values.len(),
        "value",
        |p, i, _| {
            VALUE_READS.with(|n| n.set(n.get() + 1));
            p.values[i]
        },
        |p, i, _, v| p.values[i] = v,
        ValueSource::CountableRange { from: 0, to: 3 },
        true,
    );
    let declaration =
        ScalarGroup::assignment("sequence", ScalarTarget::from_descriptor_index(0, "value"))
            .with_sequence_key(|p: &Plan, i, value| {
                p.sequence_reads.fetch_add(1, Ordering::Relaxed);
                if GLOBAL && i == ROWS - 1 && p.values[0].is_some() {
                    return Some(p.key_epoch - 1);
                }
                (value == 1).then_some(i % p.key_epoch)
            })
            .with_assignment_rule(|p, left, _, right, _| {
                EDGES.fetch_add(1, Ordering::Relaxed);
                left % p.key_epoch + 1 == right % p.key_epoch
            });
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    group
}

#[test]
fn one_arrival_separates_boundary_pairs_local_keys_and_global_validation() {
    let stable = sequence_group::<false>();
    let global = sequence_group::<true>();
    for horizon in [8, 64, 256] {
        for width in [1, 2, 4] {
            // Each occupied boundary has width² ordered pairs after placement.
            // Keep the remaining rows assigned but outside the sequence.
            let mut plan = Plan {
                values: vec![Some(2); ROWS],
                key_epoch: horizon,
                sequence_reads: &KEYS,
                capacity_reads: &EDGES,
            };
            plan.values[1..horizon * width].fill(Some(1));
            plan.values[0] = None;
            let mut local = ScalarAssignmentState::new(&stable, &plan);
            let options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
            let mut cursor =
                ScalarAssignmentMoveCursor::required(&global, &plan, options, Vec::new());
            let edits = [(0, Some(1))];
            EDGES.store(0, Ordering::Relaxed);
            assert!(local.assignment_feasible_after_edits(&stable, &plan, &edits));
            assert_eq!(EDGES.load(Ordering::Relaxed), width * width);
            assert_eq!(local.overlay.rule_scratch_len(), 1);

            plan.values[0] = Some(1);
            // Only the explicit row-update primitive has a complete local input.
            KEYS.store(0, Ordering::Relaxed);
            VALUE_READS.with(|n| n.set(0));
            local.refresh_rows(&stable, &plan, edits, false);
            assert_eq!(KEYS.load(Ordering::Relaxed), 1);
            assert_eq!(VALUE_READS.with(std::cell::Cell::get), 0);
            assert_eq!(local.assigned_by_sequence.len(), horizon);
            assert!(local
                .assigned_by_sequence
                .values()
                .all(|v| v.len() == width));
            assert_eq!(
                local.index_snapshot(),
                ScalarAssignmentState::new(&stable, &plan).index_snapshot()
            );

            // Construction knows the writer, not the dependencies of the hook.
            KEYS.store(0, Ordering::Relaxed);
            VALUE_READS.with(|n| n.set(0));
            assert!(cursor.resume_after_placement(
                &global,
                &plan,
                &[0],
                0,
                &mut ResumeScratch::default(),
            ));
            assert_eq!(VALUE_READS.with(std::cell::Cell::get), 1);
            assert_eq!(KEYS.load(Ordering::Relaxed), ROWS);
            let validated = cursor.into_state();
            assert_eq!(validated.sequence_members(2, horizon - 1), &[ROWS - 1]);
            assert_eq!(
                validated.index_snapshot(),
                ScalarAssignmentState::new(&global, &plan).index_snapshot()
            );
        }
    }
}
