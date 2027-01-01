use super::*;
use crate::stats::choice::Cost;
use crate::{DefaultCrossEntityDistanceMeter as Meter, ListVariableSlot};

#[test]
fn compact_plan_skips_untouched_owners_and_keeps_empty_destinations() {
    let region = Region {
        owners: smallvec::smallvec![1, 3, 5, 7],
        depots: SmallVec::new(),
        nodes: SmallVec::new(),
        ends: smallvec::smallvec![1, 3, 4, 6],
    };
    let rows: Rows = smallvec::smallvec![
        smallvec::smallvec![5, 3],
        smallvec::smallvec![1, 2],
        Row::new(),
        smallvec::smallvec![0, 4],
    ];
    let plan = region.plan(&rows).unwrap();
    assert_eq!(&plan.owners[..], &[1, 5, 7]);
    assert_eq!(&plan.before[..], &[1, 2, 4]);
    assert_eq!(&plan.after[..], &[2, 2, 4]);
    assert_eq!(&plan.order[..], &[3, 1, 0, 2]);
}

#[derive(Default)]
struct Work {
    cost: Cost,
    polls: usize,
    stop: usize,
}
impl Observe for Work {
    fn stopped(&mut self) -> bool {
        self.polls += 1;
        self.polls == self.stop
    }
    fn meter(&mut self) -> Option<&mut Cost> {
        Some(&mut self.cost)
    }
}

fn distance(_: &(), owner: usize, from: usize, to: usize) -> i64 {
    ((owner * from * 17 + to * 23 + from * to * owner) % 41 + 1) as i64
}

fn slot() -> ListVariableSlot<(), usize, Meter, Meter> {
    ListVariableSlot::new(
        "Owner",
        |_| 4,
        |_| unreachable!(),
        |_, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, _, _| unreachable!(),
        |_, _, _, _| unreachable!(),
        |_, i| i,
        |_, &id| id,
        |_| 8,
        Meter,
        Meter,
        "visits",
        0,
        None,
        Some(|_, _, _| unreachable!()),
        Some(|_, owner| 100 + owner),
        Some(distance),
        Some(|_, _, row| row.len() <= 4 && row.windows(2).all(|w| w[0].abs_diff(w[1]) != 5)),
        None,
        None,
        None,
        None,
    )
}

fn run(seed: u64, mode: usize, stop: usize) -> (usize, u128, u64, Option<Repartition>) {
    let n = if mode == 1 { WIDTH } else { FANOUT };
    let region = Region {
        owners: (1..=n).collect(),
        depots: (101..=100 + n).collect(),
        nodes: (1..=3 * n).collect(),
        ends: (1..=n as u8).map(|i| i * 3).collect(),
    };
    let mut rows: Rows = (0..n as u8).map(|i| (3 * i..3 * i + 3).collect()).collect();
    let mut work = Work {
        stop,
        ..Work::default()
    };
    let mut search = Search {
        slot: &slot(),
        solution: &(),
        region: &region,
        work: &mut work,
        rng: SmallRng::seed_from_u64(seed),
        route: [0; SIZE],
        distance: Some(distance),
    };
    let plan = match mode {
        0 => search.walk::<false>(&mut rows, false),
        1 => search.walk::<true>(&mut rows, true),
        _ => search.rebuild(&mut rows),
    }
    .and_then(|()| region.plan(&rows));
    let next = search.rng.random::<u64>();
    (work.polls, work.cost.probes, next, plan)
}

// Capture the original walk, extended retirement and dense regret streams.
// A different rejected trial can shift work even when the winner is unchanged.
#[test]
fn seeded_trajectories() {
    type Case = (u64, usize, usize, u128, u64, &'static [u8], &'static [u8]);
    let cases: &[Case] = &[
        (
            17,
            0,
            7907,
            46366,
            10087920935755687516,
            &[2, 4, 8, 12, 14, 18],
            &[15, 12, 11, 0, 9, 8, 4, 1, 10, 13, 2, 5, 3, 14, 6, 7, 17, 16],
        ),
        (
            26,
            0,
            7002,
            41182,
            15481219000617366249,
            &[4, 8, 12, 12, 16, 18],
            &[10, 2, 5, 4, 6, 16, 9, 0, 8, 17, 1, 7, 11, 12, 13, 14, 3, 15],
        ),
        (
            17,
            1,
            57831,
            379775,
            10119950393177023483,
            &[0, 4, 8, 12, 16, 16, 16, 20, 24, 28, 32, 36],
            &[
                24, 23, 6, 5, 8, 35, 31, 7, 28, 27, 25, 11, 19, 33, 21, 30, 16, 1, 12, 29, 10, 0,
                15, 17, 4, 2, 18, 26, 13, 3, 32, 22, 34, 9, 20, 14,
            ],
        ),
        (
            26,
            1,
            59961,
            388366,
            6178478121843801121,
            &[3, 6, 10, 14, 18, 20, 24, 28, 29, 33, 36, 36],
            &[
                7, 33, 4, 24, 20, 0, 8, 23, 31, 6, 28, 22, 30, 26, 11, 9, 16, 5, 3, 27, 19, 1, 17,
                35, 13, 29, 15, 18, 14, 12, 21, 2, 25, 10, 32, 34,
            ],
        ),
        (
            17,
            2,
            1667,
            2221,
            6873569249176779304,
            &[3, 7, 11, 14, 18, 18],
            &[5, 14, 2, 0, 1, 3, 4, 9, 15, 6, 7, 17, 10, 16, 11, 8, 12, 13],
        ),
        (
            26,
            2,
            2016,
            2464,
            17508733304866525234,
            &[0, 4, 7, 11, 15, 18],
            &[4, 10, 8, 5, 12, 1, 7, 3, 6, 9, 11, 0, 2, 13, 14, 17, 16, 15],
        ),
    ];
    for &(seed, mode, polls, probes, next, after, order) in cases {
        let (checks, cost, draw, plan) = run(seed, mode, 0);
        assert_eq!((checks, cost, draw), (polls, probes, next));
        let plan = plan.unwrap();
        assert!(plan.owners.iter().copied().eq(1..=after.len()));
        assert!(plan
            .before
            .iter()
            .copied()
            .eq((1..=after.len() as u8).map(|i| 3 * i)));
        assert_eq!(&plan.after[..], after);
        assert_eq!(&plan.order[..], order);
    }
}

#[test]
fn one_shot_cancellation_stops_at_the_same_probe() {
    for (seed, mode, probes, next) in [
        (17, 0, 3230, 7276576420767793624),
        (26, 0, 2911, 16437112981948719700),
        (17, 1, 3488, 15637127842489893462),
        (26, 1, 3054, 4178691900006523973),
        (17, 2, 1264, 6873569249176779304),
        (26, 2, 898, 17508733304866525234),
    ] {
        let (checks, cost, draw, plan) = run(seed, mode, 511);
        assert!(plan.is_none());
        assert_eq!((checks, cost, draw), (511, probes, next));
    }
}

#[test]
fn rollback_drains_distinct_cuts_after_overlapping_insertions() {
    let mut rows: Rows = smallvec::smallvec![(0..5).collect(), (5..9).collect()];
    let mut best = Checkpoint::new();
    let mut trial = Trial::default();
    trial.cut(&mut best, 1, &mut rows[1], 0, 4);
    trial.cut(&mut best, 0, &mut rows[0], 1, 2);
    assert_eq!(&trial.removed[..], &[5, 6, 7, 8, 1, 2]);
    for index in [4, 2, 0] {
        rows[0].insert(1, trial.removed[index]);
        trial.inserted(&mut best, 0, 1, &rows[0]);
    }
    trial.rollback(&mut rows);
    assert!(trial.removed.is_empty());
    assert_eq!(&rows[0][..], &[0, 1, 2, 3, 4]);
    assert_eq!(&rows[1][..], &[5, 6, 7, 8]);
}

#[test]
fn full_retirement_and_partial_repair_restore_inline() {
    let mut rows: Rows = (0..FANOUT).map(|_| Row::new()).collect();
    let mut best = Checkpoint::new();
    for (i, row) in rows.iter_mut().enumerate() {
        row.extend((i as u8..SIZE as u8).step_by(FANOUT));
    }
    let mut trial = Trial::default();
    for (i, row) in rows.iter_mut().enumerate() {
        trial.cut(&mut best, i, row, 0, row.len());
    }
    for i in 0..SIZE {
        rows[1].insert(0, trial.removed[i]);
        trial.inserted(&mut best, 1, 0, &rows[1]);
    }
    assert!(!rows[1].spilled());
    assert!(!trial.removed.spilled());
    let mut partial = Trial::default();
    partial.cut(&mut best, 1, &mut rows[1], 1, 3);
    rows[0].push(partial.removed[2]);
    partial.inserted(&mut best, 0, 0, &rows[0]);
    partial.rollback(&mut rows);
    assert!(rows[1].iter().eq(trial.removed.iter().rev()));
    best.restore(&mut rows);
    for (i, row) in rows.iter().enumerate() {
        assert!(row
            .iter()
            .copied()
            .eq((i as u8..SIZE as u8).step_by(FANOUT)));
    }
}
