use super::{ClarkeWrightAccess, RuntimeListSourceIndex};

pub(crate) struct ConstructedRoute {
    pub(crate) visits: Vec<usize>,
    pub(crate) scored_metric_class: Option<usize>,
    pub(crate) feasible_for_all_owners: bool,
    pub(crate) feasible_for_all_metric_class_owners: bool,
}

impl ConstructedRoute {
    pub(crate) fn singleton(element_idx: usize, feasible_for_all_owners: bool) -> Self {
        Self {
            visits: vec![element_idx],
            scored_metric_class: None,
            feasible_for_all_owners,
            feasible_for_all_metric_class_owners: false,
        }
    }

    pub(crate) fn can_merge_for_metric_class(&self, metric_class: usize) -> bool {
        self.scored_metric_class
            .is_none_or(|scored_metric_class| scored_metric_class == metric_class)
    }
}

/// Frozen payloads remain available for solution-dependent owner queries.
/// Only unassigned declarations participate in the phase; keep their metric
/// values at the original source offsets even when some offsets are skipped.
pub(super) struct RouteSource<'a, E> {
    declarations: &'a RuntimeListSourceIndex<E>,
    pub(super) values: Vec<usize>,
}

impl<'a, E> RouteSource<'a, E> {
    pub(super) fn new<S, A: ClarkeWrightAccess<S, Element = E>>(
        access: &A,
        declarations: &'a RuntimeListSourceIndex<E>,
        unassigned: &[usize],
    ) -> Self {
        let mut values = vec![0; declarations.source_count()];
        for entry in declarations.entries(unassigned) {
            values[entry.source_index] = access.route_value(entry.element);
        }
        Self {
            declarations,
            values,
        }
    }

    pub(super) fn element(&self, index: usize) -> &'a E {
        self.declarations.element(index)
    }

    /// Once matching is final the source offsets are no longer needed.
    pub(super) fn finish_route(&self, mut route: Vec<usize>) -> Vec<usize> {
        for idx in &mut route {
            *idx = self.values[*idx];
        }
        route
    }

    pub(super) fn route_into(
        &self,
        route: &[usize],
        values: &mut Vec<usize>,
        elements: &mut Vec<&'a E>,
    ) {
        values.clear();
        elements.clear();
        for &idx in route {
            values.push(self.values[idx]);
            elements.push(self.element(idx));
        }
    }
}

/// Traversal direction for a merge trial. Source offsets stay in their two
/// routes until the admission check has accepted both orientations.
#[derive(Clone, Copy)]
pub(super) struct MergeOrder {
    pub(super) reverse_left: bool,
    pub(super) reverse_right: bool,
}

impl MergeOrder {
    pub(super) fn visits<'a>(
        self,
        left: &'a [usize],
        right: &'a [usize],
    ) -> impl Iterator<Item = &'a usize> {
        fn oriented(route: &[usize], reverse: bool) -> impl Iterator<Item = &usize> {
            (0..route.len()).map(move |i| &route[if reverse { route.len() - 1 - i } else { i }])
        }
        oriented(left, self.reverse_left).chain(oriented(right, self.reverse_right))
    }

    pub(super) fn commit(self, left: &mut Vec<usize>, right: &mut Vec<usize>) {
        if self.reverse_left {
            left.reverse();
        }
        if self.reverse_right {
            right.reverse();
        }
        // The removed route is never reused. Release its allocation now.
        left.extend(std::mem::take(right));
    }
}
