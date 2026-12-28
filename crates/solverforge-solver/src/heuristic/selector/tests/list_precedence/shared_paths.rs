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
            let summary = graph_summary(&durations, &successors, &predecessors, true).unwrap();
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
