//! Draw nearby segments from the frozen occupied source pool.

use rand::{rngs::SmallRng, RngExt, SeedableRng};
use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;

use super::{RuinEmitter, RuinSourcePool};
use crate::stats::choice::Observe;

pub(super) fn draw<S: PlanningSolution, E: RuinEmitter<S>>(
    emitter: &E,
    solution: &S,
    pool: &RuinSourcePool,
    bounds: std::ops::RangeInclusive<usize>,
    seed: u64,
    work: &mut impl Observe,
) -> Option<E::Move> {
    let RuinSourcePool::Unrestricted(routes) = pool else {
        return None;
    };
    let limit = *bounds.end();
    if routes.len() < 3 || *bounds.start() > 8 {
        return None;
    }
    // A separate draw stream keeps ordinary Fisher-Yates draws and retries stable.
    let mut rng = SmallRng::seed_from_u64(seed);
    let (owner, len) = routes[rng.random_range(0..routes.len())];
    let pivot = (owner, rng.random_range(0..len));
    let partners = rng.random_range(2..=4.min(limit - 1).min(routes.len() - 1));
    let mut nearest = SmallVec::<[(f64, usize, usize, usize); 4]>::new();
    for &(target, count) in routes {
        if target == owner {
            continue;
        }
        let neighbor = emitter.neighbor(solution, pivot, (target, 0), count, work);
        if work.stopped() {
            return None;
        }
        let Some((distance, pos)) = neighbor else {
            continue;
        };
        // Vary the owner ranking, not the closest anchor within that owner.
        let rank = distance * rng.random_range(0.5..=1.5);
        let index = nearest.partition_point(|entry| entry.0 <= rank);
        if index < partners {
            if nearest.len() == partners {
                nearest.pop();
            }
            nearest.insert(index, (rank, target, pos, count));
        }
    }
    if nearest.len() < 2 {
        return None;
    }
    let mut removed = SmallVec::new();
    let mut extra = limit.min(8) - nearest.len() - 1;
    for (_, entity, center, count) in std::iter::once((0.0, owner, pivot.1, len)).chain(nearest) {
        let width = rng.random_range(1..=count.min(extra + 1));
        let start =
            rng.random_range((center + 1).saturating_sub(width)..=center.min(count - width));
        removed.extend((start..start + width).map(|pos| (entity, pos)));
        extra -= width - 1;
    }
    if !bounds.contains(&removed.len()) {
        return None;
    }
    emitter.regional(removed)
}
