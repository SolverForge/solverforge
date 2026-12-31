mod coupling;
mod rekey;
mod right_keys;

pub use right_keys::{GroupRightKeys, ParentChildKeys, RightKeySet, UnitKeys};

use super::{ExplainOperator, RowOrigin};
use super::{Operator, PairDelta};
use crate::api::analysis::EntityRef;
use crate::api::constraint_set::{EditCoupling, ListField};
use crate::stream::relational::count_state::{KeyId, KeyState};
use crate::stream::relational::view_plan::ViewKey;
use crate::stream::relational::{FastMap, HandleMap, RowHandle};
use std::hash::Hash;
use std::marker::PhantomData;

/// Semi/anti join over concrete row producers, answered from per-key counts.
///
/// The node retains one occurrence count per right-side key, each right row's
/// stored key contribution, and one key bucket of left rows per key. A key whose
/// count crosses the alive/dead threshold publishes or retracts every left row
/// carrying it; nothing else changes. Left rows are re-keyed from the live
/// solution on insert, so a changed key moves the row between key domains without
/// pair bookkeeping. Only left rows are published, never scored pair rows.
pub struct ExistenceNode<S, L, R, K, LK, RK> {
    left: L,
    right: R,
    left_key: LK,
    right_keys: RK,
    /// Per-key occurrence counts, left-row buckets and the current event's
    /// touched keys. The `usize`-keyed case stores dense arrays instead of
    /// hash tables, dispatched once at construction.
    keys: KeyState<K>,
    /// Per-event keys whose counts changed, in first-touch order.
    /// Emptied by the membership pass at the end of every event.
    touched: Vec<KeyId>,
    /// Each right row's stored key contribution, as key ids, for retraction
    /// without re-deriving keys from mutated values.
    right_stored: HandleMap<Vec<KeyId>>,
    /// Each left row's key id and position in that key's bucket.
    left_keys: HandleMap<(KeyId, usize)>,
    /// Whether each left row is published (its key alive matches `exists`),
    /// mirrored by membership in `accepted`.
    accepted: HandleMap<()>,
    /// Contribution buffers retired by a right retraction, reused by the next
    /// insert so each row keeps one buffer for the life of the search.
    retired: Vec<Vec<KeyId>>,
    /// Per-event scratch for reading one row's key contribution.
    key_scratch: Vec<K>,
    /// Reused child notification buffers. Membership changes go straight to
    /// the caller's output buffers.
    left_removed: Vec<RowHandle>,
    left_inserted: Vec<RowHandle>,
    right_removed: Vec<RowHandle>,
    right_inserted: Vec<RowHandle>,
    /// `(descriptor, index)` of each retraction that removed right rows and
    /// awaits the insert of the same entity. While one is open, the touched
    /// keys stay unsettled, so a right row retracted and re-inserted around a
    /// variable change publishes only the membership its change flips.
    open_retractions: Vec<(usize, usize)>,
    /// `(descriptor, index)` and stored contribution of each right row an
    /// open retraction removed, held until the entity's insert applies only
    /// the keys that moved.
    parked: Vec<(usize, usize, Vec<KeyId>)>,
    exists: bool,
    marker: PhantomData<fn() -> S>,
}
impl<S: 'static, L: Operator<S>, R: Operator<S>, K, LK, RK> ExistenceNode<S, L, R, K, LK, RK>
where
    K: Eq + Hash + 'static,
    for<'a> LK: ViewKey<L::View<'a>, Key = K>,
    for<'a> RK: RightKeySet<R::View<'a>, Key = K>,
{
    /// Creates the node. A left row is published while some right row contributes
    /// its key (`exists == true`), or while none does (`exists == false`).
    pub fn new(left: L, right: R, left_key: LK, right_keys: RK, exists: bool) -> Self {
        Self {
            left,
            right,
            left_key,
            right_keys,
            keys: KeyState::new(),
            touched: Vec::new(),
            right_stored: HandleMap::new(),
            left_keys: HandleMap::new(),
            accepted: HandleMap::new(),
            retired: Vec::new(),
            key_scratch: Vec::new(),
            left_removed: Vec::new(),
            left_inserted: Vec::new(),
            right_removed: Vec::new(),
            right_inserted: Vec::new(),
            open_retractions: Vec::new(),
            parked: Vec::new(),
            exists,
            marker: PhantomData,
        }
    }
    fn notify(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        retract: bool,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        let mut left_removed = std::mem::take(&mut self.left_removed);
        let mut left_inserted = std::mem::take(&mut self.left_inserted);
        left_removed.clear();
        left_inserted.clear();
        let mut right_removed = std::mem::take(&mut self.right_removed);
        let mut right_inserted = std::mem::take(&mut self.right_inserted);
        right_removed.clear();
        right_inserted.clear();
        if retract {
            self.left.retract(
                solution,
                descriptor,
                index,
                &mut left_removed,
                &mut left_inserted,
            );
            self.right.retract(
                solution,
                descriptor,
                index,
                &mut right_removed,
                &mut right_inserted,
            );
        } else {
            self.left.insert(
                solution,
                descriptor,
                index,
                &mut left_removed,
                &mut left_inserted,
            );
            self.right.insert(
                solution,
                descriptor,
                index,
                &mut right_removed,
                &mut right_inserted,
            );
        }
        // The director retracts an entity before its variable changes and
        // inserts it after, and every mutation ends on an insert. A right
        // retraction therefore stays open until the same entity's insert, and
        // the membership pass waits until no retraction is open: an unchanged
        // child key is taken and re-added in one settle window and flips
        // nothing.
        let begins_window = self.open_retractions.is_empty();
        if retract {
            if !right_removed.is_empty() {
                self.open_retractions.push((descriptor, index));
            }
            if let [handle] = right_removed[..] {
                if self.park_right(descriptor, index, handle) {
                    right_removed.clear();
                }
            }
        } else if let Some(position) = self
            .open_retractions
            .iter()
            .position(|&open| open == (descriptor, index))
        {
            self.open_retractions.swap_remove(position);
            self.settle_parked(solution, descriptor, index, &mut right_inserted);
        }
        let settle = self.open_retractions.is_empty();
        self.apply_changes(
            solution,
            PairDelta {
                left_removed: &left_removed,
                left_inserted: &left_inserted,
                right_removed: &right_removed,
                right_inserted: &right_inserted,
            },
            begins_window,
            settle,
            removed,
            inserted,
        );
        self.left_removed = left_removed;
        self.left_inserted = left_inserted;
        self.right_removed = right_removed;
        self.right_inserted = right_inserted;
    }
    /// Publish only membership flips, in first-touch order.
    fn settle_key(
        &mut self,
        key: KeyId,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        let should = self.keys.alive(key) == self.exists;
        let bucket: &[RowHandle] = self.keys.left_bucket(key);
        for &h in bucket.iter() {
            let settled = self.accepted.get(h).is_some() == should;
            if !settled {
                if should {
                    self.accepted.insert(h, ());
                    inserted.push(h);
                } else {
                    self.accepted.remove(h);
                    removed.push(h);
                }
            }
        }
    }
    /// Applies one event. `begins_window` starts a fresh touched-key window;
    /// `settle` runs the membership pass over every key touched since the
    /// window began. Left rows inserted while a window is open are published
    /// against the current counts; any of their keys whose count is still
    /// moving is touched, so the closing pass re-evaluates it.
    #[allow(clippy::too_many_arguments)]
    fn apply_changes(
        &mut self,
        solution: &S,
        delta: PairDelta<'_>,
        begins_window: bool,
        settle: bool,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        let PairDelta {
            left_removed,
            left_inserted,
            right_removed,
            right_inserted,
        } = delta;
        // Retract left rows first so the membership pass only touches live rows.
        for h in left_removed.iter().copied() {
            if let Some((key, position)) = self.left_keys.remove(h) {
                if let Some(moved) = self.keys.left_remove(key, position) {
                    self.left_keys
                        .get_mut(moved)
                        .expect("moved existence row")
                        .1 = position;
                }
            }
            if self.accepted.remove(h).is_some() {
                removed.push(h);
            }
        }
        if begins_window {
            self.keys.begin_event();
        }
        for h in right_removed.iter().copied() {
            if let Some(mut keys) = self.right_stored.remove(h) {
                for k in keys.drain(..) {
                    self.keys.take(k, 1);
                }
                keys.clear();
                self.retired.push(keys);
            }
        }
        for h in right_inserted.iter().copied() {
            let Some(row) = self.right.resolve(solution, h) else {
                continue;
            };
            let mut slot = self.retired.pop().unwrap_or_default();
            self.keys
                .intern_row(&mut slot, &mut self.key_scratch, |out| {
                    self.right_keys.push_keys(&row, out);
                });
            for &id in &slot {
                self.keys.add(id, 1);
            }
            self.right_stored.insert(h, slot);
        }
        // One membership pass per touched key: counts are final here, so a
        // key removed and re-added inside one window settles on its final
        // state with no set bookkeeping.
        if settle {
            self.keys.drain_touched(&mut self.touched);
            for i in 0..self.touched.len() {
                let key = self.touched[i];
                self.settle_key(key, removed, inserted);
                self.keys.release_if_unused(key);
            }
            self.touched.clear();
        }
        for h in left_inserted.iter().copied() {
            let Some(row) = self.left.resolve(solution, h) else {
                continue;
            };
            let key = self.keys.intern(self.left_key.key(&row));
            let position = self.keys.left_insert(key, h);
            self.left_keys.insert(h, (key, position));
            if self.keys.alive(key) == self.exists {
                self.accepted.insert(h, ());
                inserted.push(h);
            }
        }
    }
}
impl<S: 'static, L: Operator<S>, R: Operator<S>, K, LK, RK> Operator<S>
    for ExistenceNode<S, L, R, K, LK, RK>
where
    K: Eq + Hash + 'static,
    LK: Send + Sync + 'static,
    RK: Send + Sync + 'static,
    for<'a> LK: ViewKey<L::View<'a>, Key = K>,
    for<'a> RK: RightKeySet<R::View<'a>, Key = K>,
{
    type View<'a> = L::View<'a>;
    type Evaluation = (L::Evaluation, R::Evaluation);
    fn prepare_evaluation(&self, solution: &S) -> Self::Evaluation {
        (
            self.left.prepare_evaluation(solution),
            self.right.prepare_evaluation(solution),
        )
    }
    fn visit_evaluation<'a>(
        &'a self,
        solution: &'a S,
        evaluation: &'a Self::Evaluation,
        visitor: &mut impl FnMut(Self::View<'a>),
    ) {
        let mut counts: FastMap<K, usize> = FastMap::default();
        let mut scratch = Vec::new();
        let right_keys = &self.right_keys;
        self.right
            .visit_evaluation(solution, &evaluation.1, &mut |row| {
                scratch.clear();
                right_keys.push_keys(&row, &mut scratch);
                for k in scratch.drain(..) {
                    *counts.entry(k).or_insert(0) += 1;
                }
            });
        let left_key = &self.left_key;
        self.left
            .visit_evaluation(solution, &evaluation.0, &mut |left| {
                if counts.contains_key(&left_key.key(&left)) == self.exists {
                    visitor(left);
                }
            });
    }
    fn clear(&mut self) {
        self.left.clear();
        self.right.clear();
        self.keys.clear();
        self.touched.clear();
        self.right_stored.clear();
        self.left_keys.clear();
        self.accepted.clear();
        self.retired.clear();
        self.key_scratch.clear();
        self.open_retractions.clear();
        self.parked.clear();
        self.left_removed.clear();
        self.left_inserted.clear();
        self.right_removed.clear();
        self.right_inserted.clear();
    }
    fn initialize(&mut self, solution: &S) {
        self.clear();
        self.left.initialize(solution);
        self.right.initialize(solution);
        let left_inserted = self.left.handles();
        let right_inserted = self.right.handles();
        let mut sink_removed = Vec::new();
        let mut sink_inserted = Vec::new();
        self.apply_changes(
            solution,
            PairDelta {
                left_removed: &[],
                left_inserted: &left_inserted,
                right_removed: &[],
                right_inserted: &right_inserted,
            },
            true,
            true,
            &mut sink_removed,
            &mut sink_inserted,
        );
    }
    fn handles(&self) -> Vec<RowHandle> {
        self.left
            .handles()
            .into_iter()
            .filter(|h| self.accepted.get(*h).is_some())
            .collect()
    }
    fn resolve<'a>(&'a self, solution: &'a S, h: RowHandle) -> Option<Self::View<'a>> {
        self.accepted.get(h)?;
        self.left.resolve(solution, h)
    }
    fn edit_coupling(&self, solution: &S, descriptor: usize, list: ListField<S>) -> EditCoupling {
        self.held_values_coupling(solution, descriptor, list)
    }
    fn visit_provenance(&self, h: RowHandle, visitor: &mut impl FnMut(u32, usize, usize)) {
        if self.accepted.get(h).is_some() {
            self.left.visit_provenance(h, visitor);
        }
    }
    fn retract(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        removed.clear();
        inserted.clear();
        self.notify(solution, descriptor, index, true, removed, inserted);
    }
    fn insert(
        &mut self,
        solution: &S,
        descriptor: usize,
        index: usize,
        removed: &mut Vec<RowHandle>,
        inserted: &mut Vec<RowHandle>,
    ) {
        removed.clear();
        inserted.clear();
        self.notify(solution, descriptor, index, false, removed, inserted);
    }
}

impl<S: 'static, L: ExplainOperator<S>, R: Operator<S>, K, LK, RK> ExplainOperator<S>
    for ExistenceNode<S, L, R, K, LK, RK>
where
    K: Eq + Hash + 'static,
    LK: Send + Sync + 'static,
    RK: Send + Sync + 'static,
    for<'a> LK: ViewKey<L::View<'a>, Key = K>,
    for<'a> RK: RightKeySet<R::View<'a>, Key = K>,
{
    fn explain(
        &self,
        solution: &S,
        row: &Self::View<'_>,
        origin: RowOrigin<'_, Self::Evaluation>,
        entities: &mut Vec<EntityRef>,
    ) {
        self.left
            .explain(solution, row, origin.map(|(left, _)| left), entities);
    }
}
