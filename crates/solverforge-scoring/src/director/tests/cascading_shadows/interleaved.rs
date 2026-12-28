use super::*;

#[test]
fn reopened_owner_drops_an_intermediate_arrival() {
    let mut d = director(vec![vec![0], vec![1]], &[1, 2, 3], &[]);
    d.before_variable_changed(MACHINES, 0);
    change(&mut d, &[1], |m| m[1].push(2));
    change(&mut d, &[1], |m| m[1].truncate(1));
    d.after_variable_changed(MACHINES, 0);
    assert_eq!(d.working_solution().tasks[2].machine, None);
    assert_matches_fresh(&mut d);
}

#[test]
fn reopening_the_source_keeps_the_final_destination() {
    let mut d = director(vec![vec![0], vec![1], vec![2]], &[1, 2, 3, 4], &[]);
    for _ in 0..3 {
        d.before_variable_changed(MACHINES, 0);
        change(&mut d, &[1], |m| m[1].push(3));
        change(&mut d, &[2], |m| m[2].push(3));
        change(&mut d, &[1], |m| m[1].truncate(1));
        d.after_variable_changed(MACHINES, 0);
        assert_eq!(d.working_solution().tasks[3].machine, Some(2));
        assert_matches_fresh(&mut d);
        change(&mut d, &[2], |m| m[2].truncate(1));
        assert_eq!(d.working_solution().tasks[3].machine, None);
        assert_matches_fresh(&mut d);
    }
}
