//! Exact k-nearest-location queries for `EuclideanMetric` over a uniform grid.

use crate::metric::{leg_length, nearest_by_rank};
use crate::EuclideanMetric;

/// Writes what `RouteMetric::nearest` specifies, ranking by the same rounded
/// leg distance and index the provided method uses, so both agree exactly.
pub(crate) fn nearest(
    metric: &EuclideanMetric,
    locations: &[usize],
    k: usize,
    out: &mut Vec<usize>,
) {
    let stride = k.min(locations.len().saturating_sub(1));
    if stride == 0 {
        return;
    }
    // When nearly every other stop is requested, select and sort once per row.
    if stride >= locations.len().div_ceil(2) {
        return nearest_by_rank(metric, locations, k, out);
    }
    let coordinates = metric.coordinates();
    if locations
        .iter()
        .any(|&location| location >= coordinates.len())
    {
        // A location outside the coordinates has no position to index; the
        // provided ranking handles its undefined legs.
        return nearest_by_rank(metric, locations, k, out);
    }
    let points = Points {
        coordinates,
        locations,
    };
    let grid = Grid::new(&points);
    // Beyond this span a distance can saturate to UNREACHABLE, whose
    // finite penalty no longer respects geometric lower bounds.
    if grid.cell * grid.width.max(grid.height) as f64
        >= crate::problem_data::MAX_SAFE_LEG_COST as f64
    {
        return nearest_by_rank(metric, locations, k, out);
    }
    let mut best = Vec::<(i64, usize)>::with_capacity(stride + 1);
    for (index, &point) in points.iter().enumerate() {
        best.clear();
        let mut worst = (i64::MAX, usize::MAX);
        let (cell_x, cell_y) = grid.cell_of(point);
        let margin = grid.edge_margin(point, cell_x, cell_y);
        let mut ring = 0usize;
        loop {
            grid.visit_ring(cell_x, cell_y, ring, |cell, members| {
                // Axial distance grows on each side of the insertion point.
                // Keep the entire half-unit tie for the original index.
                let mut consider = |other: usize, gap: f64| {
                    if gap > worst.0 as f64 + 0.5 {
                        return false;
                    }
                    if other != index {
                        let key = (leg_length(point, points[other]).round() as i64, other);
                        if key < worst {
                            if best.last().is_none_or(|&last| last < key) {
                                best.push(key);
                            } else {
                                let at = best.partition_point(|&held| held < key);
                                best.insert(at, key);
                            }
                            if best.len() >= stride {
                                best.truncate(stride);
                                worst = best[stride - 1];
                            }
                        }
                    }
                    true
                };
                if members.len() <= DIRECT_SCAN {
                    for &other in members {
                        consider(other, 0.0);
                    }
                } else {
                    let vertical = grid.vertical[cell];
                    let axis = |(x, y)| if vertical { y } else { x };
                    let here = axis(point);
                    let split = members.partition_point(|&i| axis(points[i]) < here);
                    for &i in &members[split..] {
                        if !consider(i, axis(points[i]) - here) {
                            break;
                        }
                    }
                    for &i in members[..split].iter().rev() {
                        if !consider(i, here - axis(points[i])) {
                            break;
                        }
                    }
                }
            });
            // A rounded tie can still win on its original location index.
            let settled = worst.0 != i64::MAX && {
                let bound = ring as f64 * grid.cell + margin;
                let kth = worst.0 as f64;
                bound > kth + 0.5 + 1e-9 * (1.0 + kth.abs())
            };
            if settled || ring > grid.width.max(grid.height) {
                break;
            }
            ring += 1;
        }
        out.extend(best.iter().map(|&(_, other)| other));
    }
}

// Small cells are cheaper to scan than to sort and binary-search.
const DIRECT_SCAN: usize = 32;

/// Locations can repeat and need not be in coordinate-table order.
struct Points<'a> {
    coordinates: &'a [(f64, f64)],
    locations: &'a [usize],
}

impl<'a> Points<'a> {
    fn iter(&self) -> impl Iterator<Item = &'a (f64, f64)> + 'a {
        let coordinates = self.coordinates;
        self.locations
            .iter()
            .map(move |&location| &coordinates[location])
    }
}

impl std::ops::Index<usize> for Points<'_> {
    type Output = (f64, f64);

    fn index(&self, index: usize) -> &Self::Output {
        &self.coordinates[self.locations[index]]
    }
}

/// Location indexes bucketed by cell in row-major order.
struct Grid {
    min_x: f64,
    min_y: f64,
    cell: f64,
    width: usize,
    height: usize,
    cell_start: Vec<usize>,
    members: Vec<usize>,
    vertical: Vec<bool>,
}

impl Grid {
    fn new(points: &Points<'_>) -> Self {
        let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
        let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &(x, y) in points.iter() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let span_x = max_x - min_x;
        let span_y = max_y - min_y;
        // About two locations per cell over the bounding box.
        let area = (span_x.max(1.0)) * (span_y.max(1.0));
        // Even a one-cell-wide strip needs at most one interval per stop.
        let cell = (2.0 * area / points.locations.len() as f64)
            .sqrt()
            .max(span_x.max(span_y) / points.locations.len() as f64)
            .max(1e-9);
        let width = (span_x / cell) as usize + 1;
        let height = (span_y / cell) as usize + 1;
        let mut grid = Self {
            min_x,
            min_y,
            cell,
            width,
            height,
            cell_start: vec![0; width * height + 1],
            members: vec![0; points.locations.len()],
            vertical: Vec::new(),
        };
        let cells: Vec<usize> = points
            .iter()
            .map(|&point| {
                let (x, y) = grid.cell_of(point);
                y * width + x
            })
            .collect();
        for &cell_index in &cells {
            grid.cell_start[cell_index + 1] += 1;
        }
        // Fill through the end offsets, starting each at its cell's beginning.
        let mut crowded = false;
        let mut start = 0;
        for end in &mut grid.cell_start[1..] {
            let size = *end;
            crowded |= size > DIRECT_SCAN;
            *end = start;
            start += size;
        }
        for (index, &cell_index) in cells.iter().enumerate() {
            let end = &mut grid.cell_start[cell_index + 1];
            grid.members[*end] = index;
            *end += 1;
        }
        if crowded {
            grid.order_dense_cells(points);
        }
        grid
    }

    /// Use the wider local axis, independent of the shape of the whole map.
    fn order_dense_cells(&mut self, points: &Points<'_>) {
        self.vertical = vec![false; self.width * self.height];
        for (cell, range) in self.cell_start.windows(2).enumerate() {
            let members = &mut self.members[range[0]..range[1]];
            if members.len() <= DIRECT_SCAN {
                continue;
            }
            let mut min = (f64::INFINITY, f64::INFINITY);
            let mut max = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for &i in members.iter() {
                let (x, y) = points[i];
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
            }
            let vertical = max.1 - min.1 > max.0 - min.0;
            self.vertical[cell] = vertical;
            let axis = |(x, y)| if vertical { y } else { x };
            members.sort_unstable_by(|&a, &b| axis(points[a]).total_cmp(&axis(points[b])));
        }
    }

    fn edge_margin(&self, point: (f64, f64), cell_x: usize, cell_y: usize) -> f64 {
        // The closest unvisited side is at least the distance to the
        // nearest cell edge plus one cell per completed outer ring.
        let edge = |v: f64, min: f64, cell: usize, count: usize| {
            if count == 1 {
                return f64::INFINITY;
            }
            let offset = (v - min) - cell as f64 * self.cell;
            offset.min(self.cell - offset)
        };
        let margin = edge(point.0, self.min_x, cell_x, self.width).min(edge(
            point.1,
            self.min_y,
            cell_y,
            self.height,
        ));
        // Allow for rounding in the translated coordinates and cell edges.
        margin - 16.0 * f64::EPSILON * self.cell * self.width.max(self.height) as f64
    }

    fn cell_of(&self, (x, y): (f64, f64)) -> (usize, usize) {
        let cell_x = (((x - self.min_x) / self.cell) as usize).min(self.width - 1);
        let cell_y = (((y - self.min_y) / self.cell) as usize).min(self.height - 1);
        (cell_x, cell_y)
    }

    /// Visits the locations of the cells at Chebyshev distance `ring` from
    /// `(cell_x, cell_y)` that lie inside the grid.
    fn visit_ring(
        &self,
        cell_x: usize,
        cell_y: usize,
        ring: usize,
        mut visit: impl FnMut(usize, &[usize]),
    ) {
        let (cx, cy, r) = (cell_x as isize, cell_y as isize, ring as isize);
        let (width, height) = (self.width as isize, self.height as isize);
        if height == 1 || width == 1 {
            let center = cell_x + cell_y;
            let mut emit =
                |i: usize| visit(i, &self.members[self.cell_start[i]..self.cell_start[i + 1]]);
            if center >= ring {
                emit(center - ring);
            }
            if ring != 0 && center + ring < self.cell_start.len() - 1 {
                emit(center + ring);
            }
            return;
        }
        for y in (cy - r).max(0)..=(cy + r).min(height - 1) {
            let edge_row = y == cy - r || y == cy + r;
            let mut emit = |x: isize| {
                let cell = y as usize * self.width + x as usize;
                visit(
                    cell,
                    &self.members[self.cell_start[cell]..self.cell_start[cell + 1]],
                );
            };
            if edge_row {
                for x in (cx - r).max(0)..=(cx + r).min(width - 1) {
                    emit(x);
                }
            } else {
                if cx >= r {
                    emit(cx - r);
                }
                if cx + r < width {
                    emit(cx + r);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Grid, Points};
    use crate::metric::nearest_by_rank;
    use crate::{EuclideanMetric, RouteMetric};

    #[test]
    fn sparse_cells_keep_repeated_location_indexes_in_input_order() {
        let coordinates = [(0.0, 0.0), (1000.0, 0.0)];
        let points = Points {
            coordinates: &coordinates,
            locations: &[1, 0, 1, 0, 1],
        };
        assert!(std::ptr::eq(&points[2], &coordinates[1]));
        let grid = Grid::new(&points);
        assert_eq!(grid.members, [1, 3, 0, 2, 4]);
        assert_eq!(grid.cell_start[0], 0);
        assert!(grid.cell_start[1..grid.width].iter().all(|&end| end == 2));
        assert_eq!(grid.cell_start[grid.width], 5);
    }

    #[test]
    fn grid_for_a_long_narrow_corridor_keeps_cell_count_linear() {
        let points: Vec<_> = (0..512)
            .map(|i| (f64::from(i) * 1000.0, f64::from(i % 2)))
            .collect();
        let locations: Vec<_> = (0..512).rev().collect();
        let grid = Grid::new(&Points {
            coordinates: &points,
            locations: &locations,
        });
        assert!(grid.width * grid.height <= 2 * points.len());

        let metric = EuclideanMetric::new(points, 1.0);
        let (mut grid_result, mut scan_result) = (Vec::new(), Vec::new());
        metric.nearest(&locations, 8, &mut grid_result);
        nearest_by_rank(&metric, &locations, 8, &mut scan_result);
        assert_eq!(grid_result, scan_result);
    }

    #[test]
    fn corridor_storage_is_bounded_even_with_duplicates() {
        for vertical in [false, true] {
            let points: Vec<_> = (0..512)
                .map(|i| {
                    let a = f64::from(i / 3) * 10_000.0;
                    if vertical {
                        (0.0, a)
                    } else {
                        (a, 0.0)
                    }
                })
                .collect();
            let locations: Vec<_> = (0..512).collect();
            let grid = Grid::new(&Points {
                coordinates: &points,
                locations: &locations,
            });
            assert!(grid.width * grid.height <= 2 * points.len());
        }
    }
}
