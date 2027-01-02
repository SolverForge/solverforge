use super::*;
use crate::stream::relational::operator::links::Links;

impl<S: 'static, L: Operator<S>, R: Operator<S>, P, F, T> ComplementNode<S, L, R, P, F, T>
where
    P: IndexedPlan + KeyedRegain + 'static,
    for<'a> P: ExecutablePlan<L::View<'a>, R::View<'a>>,
    F: for<'a> Fn(&S, &L::View<'a>) -> T,
{
    /// Retracts one output row and its links. Takes the output fields alone, so
    /// a pass that borrows the inputs and indexes can call it.
    pub(super) fn remove_output(
        rows: &mut DenseRowStore<Output<T>>,
        default_outputs: &mut HandleMap<RowHandle>,
        left_outputs: &mut Links<RowHandle>,
        right_outputs: &mut Links<RowHandle>,
        h: RowHandle,
    ) {
        if let Some(row) = rows.retract(h) {
            match row.value {
                OutputValue::Real(id) => {
                    if let Some(moved) = left_outputs.remove_link(id.left(), h, row.left_position) {
                        rows.get_mut(moved)
                            .expect("moved complement target")
                            .left_position = row.left_position;
                    }
                    if let Some(moved) =
                        right_outputs.remove_link(id.right(), h, row.right_position)
                    {
                        rows.get_mut(moved)
                            .expect("moved complement result")
                            .right_position = row.right_position;
                    }
                }
                OutputValue::Default(input, _) => {
                    default_outputs.remove(input);
                    if let Some(moved) = left_outputs.remove_link(input, h, row.left_position) {
                        rows.get_mut(moved)
                            .expect("moved complement target")
                            .left_position = row.left_position;
                    }
                }
            }
        }
    }

    pub(super) fn emit_real(
        rows: &mut DenseRowStore<Output<T>>,
        left_outputs: &mut Links<RowHandle>,
        right_outputs: &mut Links<RowHandle>,
        left: RowHandle,
        right: RowHandle,
        inserted: &mut Vec<RowHandle>,
    ) {
        let id = JoinedIdentity::new(left, right, 0);
        let left_bucket = left_outputs.bucket(left);
        let right_bucket = right_outputs.bucket(right);
        let h = rows.insert(Output {
            value: OutputValue::Real(id),
            left_position: left_bucket.len(),
            right_position: right_bucket.len(),
        });
        left_bucket.push(h);
        right_bucket.push(h);
        inserted.push(h);
    }

    pub(super) fn emit_default(
        &mut self,
        solution: &S,
        input: RowHandle,
        inserted: &mut Vec<RowHandle>,
    ) {
        assert!(
            self.default_outputs.get(input).is_none(),
            "duplicate default output"
        );
        let row = self
            .targets
            .resolve(solution, input)
            .expect("live complement target");
        let value = (self.default)(solution, &row);
        let bucket = self.left_outputs.bucket(input);
        let h = self.rows.insert(Output {
            value: OutputValue::Default(input, value),
            left_position: bucket.len(),
            right_position: 0,
        });
        self.default_outputs.insert(input, h);
        bucket.push(h);
        inserted.push(h);
    }
}
