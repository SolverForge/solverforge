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
