use super::{CompileCondition, ExecutablePlan, IndexedPlan, PlannedCondition, Strategy};
use crate::stream::joiner::AndJoiner;
use crate::stream::relational::RowHandle;
use std::borrow::Cow;

impl<A, B> CompileCondition for AndJoiner<A, B>
where
    A: CompileCondition,
    B: CompileCondition,
    A::Plan: IndexedPlan,
    B::Plan: IndexedPlan,
    (
        <A::Plan as IndexedPlan>::Kind,
        <B::Plan as IndexedPlan>::Kind,
    ): super::ComposePlans<A::Plan, B::Plan>,
{
    type Plan = <(
        <A::Plan as IndexedPlan>::Kind,
        <B::Plan as IndexedPlan>::Kind,
    ) as super::ComposePlans<A::Plan, B::Plan>>::Plan;
    fn compile(self) -> Self::Plan {
        <(
            <A::Plan as IndexedPlan>::Kind,
            <B::Plan as IndexedPlan>::Kind,
        ) as super::ComposePlans<A::Plan, B::Plan>>::compose(
            self.first.compile(),
            self.second.compile(),
        )
    }
}
impl<A: IndexedPlan, B: IndexedPlan> IndexedPlan for AndJoiner<A, B> {
    type Kind = super::ResidualKind;
    type Indexes = (A::Indexes, B::Indexes);
    fn new_indexes(&self) -> Self::Indexes {
        (self.first.new_indexes(), self.second.new_indexes())
    }
    fn remove_left(&self, i: &mut Self::Indexes, h: RowHandle) {
        self.first.remove_left(&mut i.0, h);
        self.second.remove_left(&mut i.1, h);
    }
    fn remove_right(&self, i: &mut Self::Indexes, h: RowHandle) {
        self.first.remove_right(&mut i.0, h);
        self.second.remove_right(&mut i.1, h);
    }
}
impl<L, R, A, B> ExecutablePlan<L, R> for AndJoiner<A, B>
where
    A: ExecutablePlan<L, R> + PlannedCondition<L, R>,
    B: ExecutablePlan<L, R> + PlannedCondition<L, R>,
{
    fn insert_left(&self, i: &mut Self::Indexes, h: RowHandle, row: &L) {
        self.first.insert_left(&mut i.0, h, row);
        self.second.insert_left(&mut i.1, h, row);
    }
    fn insert_right(&self, i: &mut Self::Indexes, h: RowHandle, row: &R) {
        self.first.insert_right(&mut i.0, h, row);
        self.second.insert_right(&mut i.1, h, row);
    }
    fn insert_right_transient(&self, i: &mut Self::Indexes, h: RowHandle, row: &R) {
        self.first.insert_right_transient(&mut i.0, h, row);
        self.second.insert_right_transient(&mut i.1, h, row);
    }
    fn right_candidates<'i>(&self, i: &'i Self::Indexes, row: &L) -> Cow<'i, [RowHandle]> {
        if A::STRATEGY == Strategy::Scan && B::STRATEGY != Strategy::Scan {
            return self.second.right_candidates(&i.1, row);
        }
        let first = self.first.right_candidates(&i.0, row);
        if B::STRATEGY == Strategy::Scan {
            return first;
        }
        intersect(first, self.second.right_candidates(&i.1, row))
    }
    fn left_candidates<'i>(&self, i: &'i Self::Indexes, row: &R) -> Cow<'i, [RowHandle]> {
        if A::STRATEGY == Strategy::Scan && B::STRATEGY != Strategy::Scan {
            return self.second.left_candidates(&i.1, row);
        }
        let first = self.first.left_candidates(&i.0, row);
        if B::STRATEGY == Strategy::Scan {
            return first;
        }
        intersect(first, self.second.left_candidates(&i.1, row))
    }
}
// Keep the first plan's order. Only an unsorted membership index needs
// mutable storage; a complete match can return the original borrowed bucket.
fn intersect<'a>(
    left: Cow<'a, [RowHandle]>,
    mut right: Cow<'_, [RowHandle]>,
) -> Cow<'a, [RowHandle]> {
    if left.is_empty() || right.is_empty() {
        return Cow::Borrowed(&[]);
    }
    if left.len() == 1 {
        return if right.contains(&left[0]) {
            left
        } else {
            Cow::Borrowed(&[])
        };
    }
    if !right.is_sorted() {
        right.to_mut().sort_unstable();
    }
    let matches = |h: &RowHandle| right.binary_search(h).is_ok();
    match left {
        Cow::Owned(mut rows) => {
            rows.retain(matches);
            Cow::Owned(rows)
        }
        Cow::Borrowed(rows) => {
            // One contiguous run can be lent even when both ends were filtered.
            let mut hits = rows.iter().enumerate().filter(|(_, row)| matches(row));
            let Some((start, _)) = hits.next() else {
                return Cow::Borrowed(&[]);
            };
            let mut end = start + 1;
            let gap = hits.find(|&(index, _)| {
                if index != end {
                    return true;
                }
                end += 1;
                false
            });
            let Some((_, next)) = gap else {
                return Cow::Borrowed(&rows[start..end]);
            };
            let mut retained = Vec::with_capacity(end - start + 1);
            retained.extend_from_slice(&rows[start..end]);
            retained.push(*next);
            retained.extend(hits.map(|(_, row)| *row));
            Cow::Owned(retained)
        }
    }
}

#[test]
fn intersection_borrows_complete_buckets_and_preserves_probe_order() {
    let mut store = crate::stream::relational::DenseRowStore::new();
    let [a, b, c] = [0, 1, 2].map(|value| store.insert(value));
    let handles = [c, a, b];
    let all = intersect(Cow::Borrowed(&handles), Cow::Borrowed(&handles));
    assert!(matches!(all, Cow::Borrowed(rows) if std::ptr::eq(rows, handles.as_slice())));
    for start in 0..handles.len() {
        for end in start + 1..=handles.len() {
            let wanted = &handles[start..end];
            let result = intersect(Cow::Borrowed(&handles), Cow::Borrowed(wanted));
            assert!(matches!(result, Cow::Borrowed(rows) if std::ptr::eq(rows, wanted)));
        }
    }
    let subset = [handles[2], handles[0]];
    for left in [
        Cow::Borrowed(handles.as_slice()),
        Cow::Owned(handles.to_vec()),
    ] {
        assert_eq!(
            &*intersect(left, Cow::Borrowed(&subset)),
            &[handles[0], handles[2]]
        );
    }
}
