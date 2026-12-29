use super::graph_summary;

#[test]
fn shared_nodes_match_intersection_of_all_longest_paths() {
    // Enumerate every four-node DAG in topological order, including
    // disconnected and rejoining branches, with zero and unit durations.
    for edges in 0..64u32 {
        let mut successors = vec![vec![]; 4];
        let mut predecessors = vec![vec![]; 4];
        let mut bit = 1;
        for (i, out) in successors.iter_mut().enumerate() {
            for (j, incoming) in predecessors.iter_mut().enumerate().skip(i + 1) {
                if edges & bit != 0 {
                    out.push(j);
                    incoming.push(i);
                }
                bit <<= 1;
            }
        }
        for weights in 0..16u32 {
            let durations = std::array::from_fn::<_, 4, _>(|i| i64::from(weights >> i & 1));
            let summary =
                graph_summary(&durations, &successors, &predecessors, true, None, &mut ())
                    .unwrap()
                    .unwrap();
            let mut longest = -1;
            let mut common = 0;
            for mask in 1..16u32 {
                let nodes: Vec<usize> = (0..4).filter(|i| mask >> i & 1 != 0).collect();
                if nodes.windows(2).any(|p| !successors[p[0]].contains(&p[1])) {
                    continue;
                }
                let len = nodes.iter().map(|&i| durations[i]).sum::<i64>();
                if len > longest {
                    longest = len;
                    common = mask;
                } else if len == longest {
                    common &= mask;
                }
            }
            assert_eq!(longest, summary.makespan);
            for (i, &shared) in summary.shared.iter().enumerate() {
                assert_eq!(
                    shared != 0,
                    common >> i & 1 != 0,
                    "edges={edges} durations={weights} node={i}"
                );
            }
        }
    }
}

#[test]
fn precedence_timing_matches_reordered_fanout_but_not_duplicate_targets() {
    use solverforge_scoring::PrecedenceTiming;
    use std::borrow::Cow;
    const N: usize = 1024;
    let mut successors = vec![vec![]; N];
    successors[0] = (1..N).collect();
    let mut predecessors = vec![vec![0]; N];
    predecessors[0].clear();
    let mut scored = vec![vec![]; N];
    scored[0] = (1..N).rev().collect();
    let mut earliest = [1; N];
    earliest[0] = 0;
    let summarize = |rows: &[Vec<usize>]| {
        let labels = PrecedenceTiming {
            durations: &[1; N],
            successors: rows,
            earliest: &earliest,
            makespan: 2,
        };
        let summary = graph_summary(
            &[1; N],
            &successors,
            &predecessors,
            true,
            Some(labels),
            &mut (),
        )
        .unwrap()
        .unwrap();
        assert_eq!(&*summary.earliest, &earliest);
        assert_eq!(summary.latest, earliest);
        matches!(summary.earliest, Cow::Borrowed(_))
    };
    assert!(summarize(&scored));
    scored[0][N - 2] = 2;
    assert!(!summarize(&scored));
}
