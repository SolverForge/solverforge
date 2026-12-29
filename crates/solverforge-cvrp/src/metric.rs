use std::fmt;

use crate::problem_data::{finite_leg, MAX_SAFE_LEG_COST};

/// Source of leg distances and travel times between locations.
///
/// The stock CVRP helpers, meters and route checks read legs only through
/// this trait, so a [`ProblemData`](crate::ProblemData) can hold a dense
/// matrix or compute legs on demand. Values follow the matrix conventions:
/// [`UNREACHABLE`](crate::UNREACHABLE) or a negative value marks a leg that
/// cannot be traversed, and `None` marks a location outside the metric.
pub trait RouteMetric: Clone + fmt::Debug + Send + Sync + 'static {
    /// Distance from `from` to `to`; `None` when either is outside the metric.
    fn distance(&self, from: usize, to: usize) -> Option<i64>;

    /// Travel time from `from` to `to`; `None` when either is outside the
    /// metric.
    fn travel_time(&self, from: usize, to: usize) -> Option<i64>;

    /// Whether every leg among `route`'s visits and `depot` is defined, given
    /// that `max_node` is the largest of them.
    fn covers(&self, route: &[usize], depot: usize, max_node: usize) -> bool;

    /// Appends, for each of `locations` in order, the indexes into
    /// `locations` of its `min(k, locations.len() - 1)` nearest other
    /// locations by leg distance, nearest first, ties by lower index. A leg
    /// that is undefined or cannot be traversed ranks as the large finite cost
    /// the stock savings distance gives it.
    ///
    /// The provided method ranks every other location for each one, in time
    /// quadratic and memory linear in `locations.len()`.
    fn nearest(&self, locations: &[usize], k: usize, out: &mut Vec<usize>) {
        nearest_by_rank(self, locations, k, out);
    }
}

/// `RouteMetric::nearest` by ranking every other location for each one.
pub(crate) fn nearest_by_rank<M: RouteMetric>(
    metric: &M,
    locations: &[usize],
    k: usize,
    out: &mut Vec<usize>,
) {
    let stride = k.min(locations.len().saturating_sub(1));
    if stride == 0 {
        return;
    }
    let mut ranked = Vec::with_capacity(locations.len());
    for (index, &from) in locations.iter().enumerate() {
        ranked.clear();
        ranked.extend(
            locations
                .iter()
                .enumerate()
                .filter(|&(other, _)| other != index)
                .map(|(other, &to)| (leg_rank(metric.distance(from, to)), other)),
        );
        ranked.select_nth_unstable(stride - 1);
        ranked[..stride].sort_unstable();
        out.extend(ranked[..stride].iter().map(|&(_, other)| other));
    }
}

/// The savings-distance rank of a metric leg.
#[inline]
pub(crate) fn leg_rank(distance: Option<i64>) -> i64 {
    distance.and_then(finite_leg).unwrap_or(MAX_SAFE_LEG_COST)
}

/// Dense distance and travel-time tables, indexed `[from][to]`.
///
/// Holds exactly the values a caller supplies: rows may differ in length,
/// and a leg outside a row is undefined, so a route touching it is not
/// structurally valid.
#[derive(Clone, Debug)]
pub struct DenseMatrix {
    /// Distance from location `[from][to]`.
    pub distances: Vec<Vec<i64>>,
    /// Travel time from location `[from][to]`.
    pub travel_times: Vec<Vec<i64>>,
}

impl DenseMatrix {
    /// Builds the metric from a distance table and a travel-time table.
    pub fn new(distances: Vec<Vec<i64>>, travel_times: Vec<Vec<i64>>) -> Self {
        Self {
            distances,
            travel_times,
        }
    }
}

impl RouteMetric for DenseMatrix {
    #[inline]
    fn distance(&self, from: usize, to: usize) -> Option<i64> {
        self.distances.get(from)?.get(to).copied()
    }

    #[inline]
    fn travel_time(&self, from: usize, to: usize) -> Option<i64> {
        self.travel_times.get(from)?.get(to).copied()
    }

    fn covers(&self, route: &[usize], depot: usize, max_node: usize) -> bool {
        if max_node >= self.distances.len() || max_node >= self.travel_times.len() {
            return false;
        }
        route.iter().chain(std::iter::once(&depot)).all(|&node| {
            self.distances[node].len() > max_node && self.travel_times[node].len() > max_node
        })
    }
}

/// Straight-line legs between planar coordinates, computed on demand.
///
/// Distance is the Euclidean length of the leg, `sqrt(dx² + dy²)`, rounded to
/// the nearest integer with halves away from zero (TSPLIB `EUC_2D`); travel
/// time is that length divided by `speed`, rounded the same way. Memory is
/// linear in the location count.
#[derive(Clone, Debug)]
pub struct EuclideanMetric {
    coordinates: Vec<(f64, f64)>,
    speed: f64,
}

impl EuclideanMetric {
    /// Builds the metric from one `(x, y)` per location and a travel speed in
    /// distance units per time unit.
    ///
    /// # Panics
    ///
    /// Panics when `speed` is not finite and positive, or a coordinate is not
    /// finite.
    pub fn new(coordinates: Vec<(f64, f64)>, speed: f64) -> Self {
        assert!(
            speed.is_finite() && speed > 0.0,
            "EuclideanMetric speed must be finite and positive, got {speed}"
        );
        assert!(
            coordinates
                .iter()
                .all(|(x, y)| x.is_finite() && y.is_finite()),
            "EuclideanMetric coordinates must be finite"
        );
        Self { coordinates, speed }
    }

    /// The `(x, y)` coordinates, one per location.
    pub fn coordinates(&self) -> &[(f64, f64)] {
        &self.coordinates
    }

    /// The travel speed in distance units per time unit.
    pub fn speed(&self) -> f64 {
        self.speed
    }

    #[inline]
    fn length(&self, from: usize, to: usize) -> Option<f64> {
        Some(leg_length(
            *self.coordinates.get(from)?,
            *self.coordinates.get(to)?,
        ))
    }
}

/// Shared by the metric and the grid's already resolved coordinates.
#[inline]
pub(crate) fn leg_length((x, y): (f64, f64), (u, v): (f64, f64)) -> f64 {
    squared_length(u - x, v - y).sqrt()
}

#[inline]
fn squared_length(dx: f64, dy: f64) -> f64 {
    dx * dx + dy * dy
}

// Squaring can overflow or underflow even when the travel time fits.
#[cold]
fn scaled_time((x, y): (f64, f64), (u, v): (f64, f64), speed: f64) -> f64 {
    // Scale before subtraction only if the difference itself overflowed.
    let scaled = |a: f64, b: f64| {
        let d = a - b;
        if d.is_finite() {
            d / speed
        } else {
            a / speed - b / speed
        }
    };
    scaled(u, x).hypot(scaled(v, y))
}

impl RouteMetric for EuclideanMetric {
    #[inline]
    fn distance(&self, from: usize, to: usize) -> Option<i64> {
        self.length(from, to).map(|length| length.round() as i64)
    }

    #[inline]
    fn travel_time(&self, from: usize, to: usize) -> Option<i64> {
        let &(x, y) = self.coordinates.get(from)?;
        let &(u, v) = self.coordinates.get(to)?;
        let squared = squared_length(u - x, v - y);
        let time = if squared.is_normal() {
            squared.sqrt() / self.speed
        } else {
            scaled_time((x, y), (u, v), self.speed)
        };
        Some(time.round() as i64)
    }

    fn covers(&self, _route: &[usize], _depot: usize, max_node: usize) -> bool {
        max_node < self.coordinates.len()
    }

    /// Answers from a uniform grid over the locations, visiting cells in rings
    /// around each location until no closer location can remain, in time
    /// about linear in `locations.len() * k` for spread-out coordinates.
    fn nearest(&self, locations: &[usize], k: usize, out: &mut Vec<usize>) {
        crate::euclidean_grid::nearest(self, locations, k, out);
    }
}
