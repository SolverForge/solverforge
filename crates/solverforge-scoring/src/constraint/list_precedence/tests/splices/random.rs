use super::shared_downstream::{check, unit_plan};
use super::*;

/// A deterministic pseudo-random sequence (64-bit LCG).
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % bound
    }
}

/// Moves a segment within or between owners, or reverses it in place.
fn random_splice(rng: &mut Lcg, routes: &[Route]) -> (Vec<ListSplice>, Vec<Route>) {
    let src = loop {
        let owner = rng.below(routes.len());
        if !routes[owner].tasks.is_empty() {
            break owner;
        }
    };
    let len = routes[src].tasks.len();
    let start = rng.below(len);
    let count = 1 + rng.below((len - start).min(4));
    let dst = rng.below(routes.len());
    let at = rng.below(routes[dst].tasks.len() + 1);
    let mut after = routes.to_vec();
    if src == dst && (start..=start + count).contains(&at) {
        after[src].tasks[start..start + count].reverse();
        return (vec![cut(src, start, count, count)], after);
    }
    let moved: Vec<_> = after[src].tasks.drain(start..start + count).collect();
    let target = if src == dst && at > start {
        at - count
    } else {
        at
    };
    after[dst].tasks.splice(target..target, moved);
    let mut cuts = vec![cut(src, start, count, 0), cut(dst, at, 0, count)];
    if src == dst && at < start {
        cuts.reverse();
    }
    (cuts, after)
}

/// The cuts that undo `cuts`, in the coordinates of the edited routes.
fn inverse(cuts: &[ListSplice]) -> Vec<ListSplice> {
    let mut undo = Vec::new();
    for group in cuts.chunk_by(|a, b| a.owner == b.owner) {
        let (mut removed, mut inserted) = (0, 0);
        for c in group {
            let start = c.start + inserted - removed;
            undo.push(cut(c.owner, start, c.inserted, c.removed));
            removed += c.removed;
            inserted += c.inserted;
        }
    }
    undo
}

/// Writes `after`, announced as one splice batch or as plain owner changes.
fn apply(
    c: &mut ListPrecedenceMakespanConstraint<Plan>,
    p: &mut Plan,
    score: &mut HardSoftScore,
    cuts: &[ListSplice],
    after: Vec<Route>,
    batched: bool,
) {
    let mut owners: Vec<_> = cuts.iter().map(|cut| cut.owner).collect();
    owners.dedup();
    for &owner in &owners {
        c.on_retract(p, owner, 0);
    }
    p.routes = after;
    if batched {
        c.prepare_list_splices(p, 0, cuts);
    }
    for owner in owners {
        *score = *score + c.on_insert(p, owner, 0);
    }
}

#[test]
fn random_splices_match_topological_starts_after_trial_undo_and_commit() {
    let size = 20;
    let (mut cyclic, mut commits, mut ties) = (0, 0, 0);
    for seed in 0..32 {
        let mut rng = Lcg(seed);
        let mut routes = vec![Vec::new(); 4];
        for node in 0..size {
            routes[rng.below(4)].push(node);
        }
        let mut p = unit_plan(routes);
        for node in 0..size {
            // Mostly zero and unit durations, so starts and paths often tie.
            p.tasks[node].duration = [0, 0, 1, 1, 5][rng.below(5)];
            if node + 1 < size && rng.below(2) == 0 {
                p.tasks[node].next = Some(node + 1 + rng.below(size - node - 1));
            }
        }
        let mut c = constraint();
        let mut score = c.initialize(&p);
        assert!(check(&c, &p, score));

        for _ in 0..100 {
            let initial = score;
            let before = p.routes.to_vec();
            let (cuts, after) = random_splice(&mut rng, &before);
            apply(&mut c, &mut p, &mut score, &cuts, after, rng.below(2) == 0);
            let acyclic = check(&c, &p, score);
            if acyclic {
                // Two tasks of positive length with the latest finish cannot
                // precede each other, so they end separate critical paths.
                let state = c.state.as_ref().unwrap();
                let ends = (0..size)
                    .filter(|&n| state.durations[n] > 0 && state.finishes[n] == state.makespan)
                    .count();
                ties += usize::from(ends > 1);
            } else {
                cyclic += 1;
            }

            // A second trial on top must restore the first, cyclic or not.
            if rng.below(2) == 0 {
                let outer = score;
                let trial = p.routes.to_vec();
                let (cuts, after) = random_splice(&mut rng, &trial);
                apply(&mut c, &mut p, &mut score, &cuts, after, rng.below(2) == 0);
                check(&c, &p, score);
                let undo = inverse(&cuts);
                apply(&mut c, &mut p, &mut score, &undo, trial, rng.below(2) == 0);
                assert_eq!(check(&c, &p, score), acyclic);
                assert_eq!(score, outer);
            }

            if acyclic && rng.below(2) == 0 {
                commits += 1;
                continue;
            }
            let undo = inverse(&cuts);
            apply(&mut c, &mut p, &mut score, &undo, before, rng.below(2) == 0);
            assert!(check(&c, &p, score));
            assert_eq!(score, initial);
        }
    }
    assert!(cyclic > 0 && commits > 0 && ties > 0);
}
