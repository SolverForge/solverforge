use super::*;

/// Unit tasks without fixed arcs, assigned to the given routes.
pub(super) fn unit_plan(routes: Vec<Vec<usize>>) -> Plan {
    let size: usize = routes.iter().map(Vec::len).sum();
    Plan {
        tasks: (0..size)
            .map(|_| Task {
                duration: 1,
                next: None,
                owner: None,
            })
            .collect(),
        routes: routes.into_iter().map(|tasks| Route { tasks }).collect(),
        score: None,
    }
}

/// Start times from the plan alone, or `None` when its arcs form a cycle.
fn topological_starts(p: &Plan) -> Option<Vec<i64>> {
    let mut arcs: Vec<Edge> = p
        .tasks
        .iter()
        .enumerate()
        .filter_map(|(node, task)| task.next.map(|next| (node, next)))
        .collect();
    for route in &p.routes {
        arcs.extend(route.tasks.windows(2).map(|pair| (pair[0], pair[1])));
    }
    let mut outgoing = vec![Vec::new(); p.tasks.len()];
    let mut waiting = vec![0; p.tasks.len()];
    for (from, to) in arcs {
        outgoing[from].push(to);
        waiting[to] += 1;
    }
    let mut ready: Vec<_> = (0..waiting.len()).filter(|&n| waiting[n] == 0).collect();
    let mut starts = vec![0i64; waiting.len()];
    let mut done = 0;
    while let Some(node) = ready.pop() {
        done += 1;
        for &next in &outgoing[node] {
            starts[next] = starts[next].max(starts[node] + p.tasks[node].duration as i64);
            waiting[next] -= 1;
            if waiting[next] == 0 {
                ready.push(next);
            }
        }
    }
    (done == starts.len()).then_some(starts)
}

/// Checks the running score and every cached time. Returns whether the graph is acyclic.
pub(super) fn check(
    c: &ListPrecedenceMakespanConstraint<Plan>,
    p: &Plan,
    score: HardSoftScore,
) -> bool {
    let state = c.state.as_ref().unwrap();
    let Some(starts) = topological_starts(p) else {
        assert_eq!(score, HardSoftScore::of(-(p.tasks.len() as i64), 0));
        assert!(c.precedence_timing(0).is_none());
        return false;
    };
    let finishes: Vec<_> = starts
        .iter()
        .zip(&p.tasks)
        .map(|(start, task)| start + task.duration as i64)
        .collect();
    assert_eq!(state.earliest, starts);
    assert_eq!(state.finishes, finishes);
    assert_eq!(score, HardSoftScore::of(0, -finishes.iter().max().unwrap()));
    assert!(c.precedence_timing(0).is_some());
    true
}

/// Applies one batch whose cuts are grouped by owner.
fn edit(
    c: &mut ListPrecedenceMakespanConstraint<Plan>,
    p: &mut Plan,
    score: &mut HardSoftScore,
    cuts: &[ListSplice],
    write: impl FnOnce(&mut [Route]),
) {
    let mut owners: Vec<_> = cuts.iter().map(|cut| cut.owner).collect();
    owners.dedup();
    for &owner in &owners {
        c.on_retract(p, owner, 0);
    }
    write(&mut p.routes);
    c.prepare_list_splices(p, 0, cuts);
    for owner in owners {
        *score = *score + c.on_insert(p, owner, 0);
    }
}

fn visits(c: &ListPrecedenceMakespanConstraint<Plan>) -> usize {
    c.state.as_ref().unwrap().scratch_queue.len()
}

#[test]
fn opposite_edits_on_two_owners_do_not_retime_their_shared_tail() {
    for (chain, tail, duration) in [
        (4, 8, 1),
        (4, 512, 1),
        (64, 512, 1),
        (4, 512, 0),
        (64, 512, 0),
    ] {
        // Node 0 moves between the head of node 1 and the head of the chain.
        // Either way the later branch releases the join at the same time.
        let join = 2 + chain;
        let mut p = unit_plan(vec![
            vec![0, 1],
            (2..join).collect(),
            (join..join + tail).collect(),
        ]);
        p.tasks[0].duration = 5;
        // With zero durations all relays tie with the join in the heap.
        for task in &mut p.tasks[2..=join] {
            task.duration = duration;
        }
        p.tasks[1].duration = chain * duration;
        p.tasks[1].next = Some(join);
        p.tasks[join - 1].next = Some(join);
        let mut c = constraint();
        let mut score = c.initialize(&p);
        assert!(check(&c, &p, score));
        let initial = score;
        for (src, dst) in [(0, 1), (1, 0), (0, 1)] {
            let cuts = [cut(src, 0, 1, 0), cut(dst, 0, 0, 1)];
            edit(&mut c, &mut p, &mut score, &cuts, |routes| {
                let moved = routes[src].tasks.remove(0);
                routes[dst].tasks.insert(0, moved);
            });
            assert!(check(&c, &p, score));
            assert_eq!(score, initial);
            // Node 1, the chain and the join, each once, and none of the tail.
            let mut visited = c.state.as_ref().unwrap().scratch_queue.to_vec();
            visited.sort_unstable();
            assert_eq!(visited, (1..=join).collect::<Vec<_>>());
        }
    }
}

#[test]
fn cycle_closed_by_two_appends_recovers_before_a_distant_retiming() {
    for tail in [8, 512] {
        // Appending 4 after 0 and 5 after 1 closes 0 -> 4 -> 1 -> 5 -> 0.
        // Each append alone is acyclic.
        let mut p = unit_plan(vec![
            vec![0],
            vec![1],
            vec![4],
            vec![5],
            vec![2, 3],
            (6..6 + tail).collect(),
        ]);
        p.tasks[4].next = Some(1);
        p.tasks[5].next = Some(0);
        p.tasks[1].next = Some(6);
        let mut c = constraint();
        let mut score = c.initialize(&p);
        assert!(check(&c, &p, score));
        let initial = score;

        let join = [
            cut(0, 1, 0, 1),
            cut(2, 0, 1, 0),
            cut(1, 1, 0, 1),
            cut(3, 0, 1, 0),
        ];
        let split = [
            cut(0, 1, 1, 0),
            cut(2, 0, 0, 1),
            cut(1, 1, 1, 0),
            cut(3, 0, 0, 1),
        ];
        let transfer = |routes: &mut [Route], src: usize, dst: usize| {
            let moved = routes[src].tasks.pop().unwrap();
            routes[dst].tasks.push(moved);
        };

        for _ in 0..2 {
            edit(&mut c, &mut p, &mut score, &join, |routes| {
                transfer(routes, 2, 0);
                transfer(routes, 3, 1);
            });
            assert!(!check(&c, &p, score));
            assert_eq!(c.state.as_ref().unwrap().probe_visits, 3);

            // A full undo restores the cached times without reading any finish.
            c.state.as_mut().unwrap().finish_reads = 0;
            edit(&mut c, &mut p, &mut score, &split, |routes| {
                transfer(routes, 0, 2);
                transfer(routes, 1, 3);
            });
            assert!(check(&c, &p, score));
            assert_eq!(score, initial);
            assert_eq!(c.state.as_ref().unwrap().finish_reads, 0);

            // The recovered times must still carry a local change to the far tail.
            for append in [true, false] {
                let cuts = if append { &join[..2] } else { &split[..2] };
                edit(&mut c, &mut p, &mut score, cuts, |routes| {
                    let (src, dst) = if append { (2, 0) } else { (0, 2) };
                    transfer(routes, src, dst);
                });
                assert!(check(&c, &p, score));
                assert_eq!(visits(&c), tail + 2);
                assert_eq!(
                    c.state.as_ref().unwrap().probe_visits,
                    if append { 2 } else { 0 }
                );
            }
            assert_eq!(score, initial);
        }

        // Undoing one owner's append must not restore the pre-cycle times.
        edit(&mut c, &mut p, &mut score, &join, |routes| {
            transfer(routes, 2, 0);
            transfer(routes, 3, 1);
        });
        assert!(!check(&c, &p, score));
        edit(&mut c, &mut p, &mut score, &split[2..], |routes| {
            transfer(routes, 1, 3);
        });
        assert!(check(&c, &p, score));
        assert_ne!(score, initial);
        edit(&mut c, &mut p, &mut score, &split[..2], |routes| {
            transfer(routes, 0, 2);
        });
        assert!(check(&c, &p, score));
        assert_eq!(score, initial);
        assert_eq!(visits(&c), tail + 2);
    }
}
