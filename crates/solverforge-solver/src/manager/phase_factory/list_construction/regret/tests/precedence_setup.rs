use super::super::super::ListRegretInsertionPhase;
use super::{prepare_frontier, PrecedenceOutcome, GENERATION_POLL_INTERVAL};
use crate::builder::context::bind_runtime_list_source;
use crate::test_utils::TestSolution;

#[test]
fn one_shot_stop_during_owner_or_graph_setup_prevents_fallback() {
    let solution = TestSolution::new();
    let access = ListRegretInsertionPhase::<TestSolution, usize>::new(
        |_| GENERATION_POLL_INTERVAL + 1,
        |_| Vec::new(),
        |_| 1,
        |_, _| 0,
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, index| index,
        |_, element| *element,
        0,
    );
    let (source, entries) = bind_runtime_list_source(&access, &solution)
        .unwrap()
        .into_parts();
    assert!(matches!(
        prepare_frontier(&access, &solution, &source, &entries, 1, || false),
        Err(PrecedenceOutcome::Unsupported)
    ));
    let access = access.with_element_owner_fn(Some(|_, _| Some(0)));
    assert!(matches!(
        prepare_frontier(&access, &solution, &source, &entries, 1, || false),
        Err(PrecedenceOutcome::Unsupported)
    ));
    let access = access.with_precedence_hooks(Some(|_, _| 1), Some(|_, _, _| {}));
    let mut total = 0;
    assert!(
        prepare_frontier(&access, &solution, &source, &entries, 1, || {
            total += 1;
            false
        })
        .is_ok()
    );
    assert!(total > entries.len().div_ceil(GENERATION_POLL_INTERVAL));
    for stop_at in 1..=total {
        let mut polls = 0;
        let result = prepare_frontier(&access, &solution, &source, &entries, 1, || {
            polls += 1;
            polls == stop_at
        });
        assert!(matches!(result, Err(PrecedenceOutcome::Handled)));
        assert_eq!(polls, stop_at);
    }
}
