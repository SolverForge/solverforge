//! Allocate learning slots only for phases that can use them.
use super::*;

impl Ledger {
    #[cfg(test)]
    pub(crate) fn new(layout: Vec<Vec<usize>>, capacity: usize) -> Self {
        Self::for_search(layout, capacity, true)
    }

    pub(crate) fn for_search(layout: Vec<Vec<usize>>, capacity: usize, adaptive: bool) -> Self {
        let mut report = WorkReport::default();
        let mut offsets = Vec::new();
        let mut groups = Vec::new();
        let mut width = 0;
        let mut families = Vec::new();
        let mut family_edge = Vec::new();
        for sizes in layout {
            offsets.push(width);
            let mut size = sizes.len();
            family_edge.resize(width + size, None);
            groups.push(
                sizes
                    .into_iter()
                    .map(|count| {
                        if count == 0 {
                            return None;
                        }
                        let base = size;
                        let id = families.len();
                        families.push((report.nodes.len(), base));
                        family_edge.extend((0..count).map(|i| Some((id, i))));
                        size += count;
                        Some(base)
                    })
                    .collect(),
            );
            report.nodes.push(vec![Counts::default(); size]);
            width += size;
        }
        Self {
            policies: if adaptive {
                (0..report.nodes.len() + families.len())
                    .map(|_| None)
                    .collect()
            } else {
                Vec::new()
            },
            interval_ranks: (0..families.len())
                .map(|_| IntervalRank::default())
                .collect(),
            families,
            family_edge,
            learn_family: false,
            membership: membership::Membership::default(),
            penalties: penalties::Penalties::default(),
            sequences: Vec::new(),
            meter: Cost::default(),
            trace_turns: false,
            protect_effects: false,
            extended_escape: false,
            deferred: false,
            resume: vec![None; report.nodes.len()],
            carried: vec![Cost::default(); report.nodes.len()],
            report,
            offsets,
            groups,
            width,
            pending: (0..width.checked_mul(capacity + 1).unwrap())
                .map(|_| Pending::default())
                .collect(),
            turns: (0..=capacity)
                .map(|_| Turn {
                    touched: Vec::with_capacity(width),
                    trial: TrialCost::default(),
                })
                .collect(),
            slot: 0,
            winner: Vec::with_capacity(width),
            selected: None,
            node: 0,
            leaf: 0,
        }
    }
}
