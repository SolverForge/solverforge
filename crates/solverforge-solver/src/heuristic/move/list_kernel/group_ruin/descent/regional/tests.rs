use super::*;

mod restoration;

#[test]
fn unequal_tail_gain_then_return_transfer_reopens_with_current_lengths() {
    let plan = GroupRuinPlan {
        removed: [(4, 0), (4, 1), (7, 0)].into_iter().collect(),
        unit_ends: (1..=3).collect(),
        bounds: Default::default(),
        regional: true,
        eliminate: false,
        widen: true,
        chain: false,
        skip_empty_destinations: false,
    };
    let mut rows: RuinUndo = [(4, 0, 0), (4, 1, 1), (7, 0, 2)].into_iter().collect();
    let mut probes = 0;
    let mut lengths = [2, 1];
    search(
        &plan,
        &[4, 7],
        &mut lengths,
        &mut rows,
        |pair, rows, edit| {
            probes += 1;
            match probes {
                3 => {
                    assert!(matches!(edit, Edit::SwapRuns([0, 1], [2])));
                    edit.apply(rows, false);
                    assert_eq!(rows.as_slice(), &[(7, 0, 0), (7, 1, 1), (4, 0, 2)]);
                }
                5 => {
                    assert!(matches!(edit, Edit::SwapRuns([2], [0, 1])));
                    return Some(false);
                }
                8 => {
                    assert!(matches!(
                        edit,
                        Edit::Transfer([0, 1], (7, 0), (4, 0), false)
                    ));
                    edit.apply(rows, false);
                }
                // The empty owner has just one gap, even at later ranks.
                _ if probes > 8 && pair == [4, 7] => {
                    assert!(matches!(edit, Edit::Transfer(_, (4, _), (7, 0), _)));
                    return Some(false);
                }
                _ => return Some(false),
            }
            Some(true)
        },
    );
    assert_eq!(rows.as_slice(), &[(4, 0, 0), (4, 1, 1), (4, 2, 2)]);
    assert_eq!(lengths, [3, 0]);
    assert_eq!(probes, 26);
}
