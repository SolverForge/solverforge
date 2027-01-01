use super::EntityOrder;
use crate::phase::control::{sort_observed, GENERATION_POLL_INTERVAL};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Entities {
    remaining: Range<usize>,
    ranked: Vec<(i64, usize)>,
}

impl Entities {
    pub(super) fn clear(&mut self) {
        self.remaining = 0..0;
        self.ranked.clear();
    }

    pub(super) fn prepare(
        &mut self,
        order: EntityOrder,
        count: usize,
        mut key: impl FnMut(usize) -> i64,
        mut stopped: impl FnMut() -> bool,
    ) -> Option<()> {
        self.clear();
        if order != EntityOrder::Canonical {
            self.ranked.reserve(count.min(GENERATION_POLL_INTERVAL));
            for index in 0..count {
                if index != 0 && index.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
                    return None;
                }
                self.ranked.push((key(index), index));
            }
            sort_observed(
                &mut self.ranked,
                |(a, i), (b, j)| {
                    let by_key = if order == EntityOrder::DescendingKey {
                        b.cmp(a)
                    } else {
                        a.cmp(b)
                    };
                    by_key.then(i.cmp(j))
                },
                stopped,
            )?;
        }
        // Partial rankings remain scratch, never visible to the placement cursor.
        self.remaining = 0..count;
        Some(())
    }

    pub(super) fn peek(&self) -> Option<usize> {
        let index = self.remaining.start;
        (index < self.remaining.end).then(|| {
            if self.ranked.is_empty() {
                index
            } else {
                self.ranked[index].1
            }
        })
    }

    pub(super) fn advance(&mut self) {
        self.remaining.next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::{ScalarVariableSlot, ValueSource};
    use crate::phase::construction::{EntityPlacer, EntityPlacerCursor};
    use crate::test_utils::{create_nqueens_descriptor, NQueensSolution};
    use solverforge_config::{ConstructionHeuristicConfig, ConstructionHeuristicType};
    use solverforge_scoring::ScoreDirector;
    use std::cell::Cell;

    #[test]
    fn canonical_entities_are_a_lazy_range() {
        let mut entities = Entities::default();
        entities
            .prepare(
                EntityOrder::Canonical,
                usize::MAX,
                |_| panic!(),
                || panic!(),
            )
            .unwrap();
        assert_eq!(entities.ranked.capacity(), 0);
        assert_eq!(entities.peek(), Some(0));
        entities.advance();
        assert_eq!(entities.peek(), Some(1));
    }

    #[test]
    fn interrupted_entity_queue_retries_the_slot_and_ranks_each_row_once() {
        thread_local! {
            static KEYS: Cell<usize> = const { Cell::new(0) };
        }
        let slot = ScalarVariableSlot::new(
            0,
            0,
            "Queen",
            |s: &NQueensSolution| s.queens.len(),
            "row",
            |s, i, _| s.queens[i].row.map(|row| row as usize),
            |s, i, _, row| s.queens[i].row = row.map(|row| row as i64),
            ValueSource::CountableRange { from: 0, to: 2 },
            false,
        )
        .with_construction_entity_order_key(|_, index, _| {
            assert_eq!(KEYS.get(), index);
            KEYS.set(index + 1);
            Some((index % 2) as i64)
        });
        let model: crate::RuntimeModel<NQueensSolution, usize, (), ()> =
            crate::RuntimeModel::new(vec![crate::VariableSlot::Scalar(slot)]);
        let count = GENERATION_POLL_INTERVAL + 3;
        let director = ScoreDirector::simple(
            NQueensSolution::uninitialized(count),
            create_nqueens_descriptor(),
            |s, _| s.queens.len(),
        );
        for (heuristic, first) in [
            (ConstructionHeuristicType::AllocateEntityFromQueue, 0),
            (ConstructionHeuristicType::FirstFitDecreasing, 1),
        ] {
            let plan = super::super::descriptor_placer(
                &ConstructionHeuristicConfig {
                    construction_heuristic_type: heuristic,
                    ..Default::default()
                },
                vec![super::super::ScalarOrMixedSlotOrder::Scalar {
                    construction_slot_index: 0,
                }],
            );
            let mut cursor = plan.bind(model.providers()).open_cursor(&director);
            KEYS.set(0);
            assert!(cursor
                .next_placement(&director, |_| panic!("partial order"), || KEYS.get() > 0)
                .is_none());
            assert_eq!(KEYS.get(), GENERATION_POLL_INTERVAL);
            KEYS.set(0);
            assert!(cursor
                .next_placement(
                    &director,
                    |_| panic!("partial sort"),
                    || KEYS.get() == count,
                )
                .is_none());
            assert_eq!(cursor.next_slot_index, 0);
            assert!(cursor.entity_indices.peek().is_none());
            KEYS.set(0);
            for expected in (first..count)
                .step_by(2)
                .chain((1 - first..count).step_by(2))
            {
                let placement = cursor
                    .next_placement(&director, |_| false, || false)
                    .unwrap();
                assert_eq!(placement.entity_ref.entity_index, expected);
                cursor.recycle(placement);
            }
            assert_eq!(KEYS.get(), count);
        }
    }
}
