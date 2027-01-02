use super::super::{MergedSource, Projection, ProjectionSink, SingleSource};
use super::*;
use crate::stream::collection_extract::{source, ChangeSource};
use crate::stream::filter::TrueFilter;

struct Emit;
impl Projection<usize> for Emit {
    type Out = usize;
    const MAX_EMITS: usize = 2;

    fn project<Sink: ProjectionSink<usize>>(&self, input: &usize, sink: &mut Sink) {
        sink.emit(*input);
    }
}

#[test]
fn retraction_transfers_the_first_bucket_and_retires_shared_rows_once() {
    let input = || {
        SingleSource::new(
            source(Vec::<usize>::as_slice, ChangeSource::Descriptor(0)),
            TrueFilter,
            Emit,
        )
    };
    let mut node = SourceNode::new(MergedSource::new(input(), input()));
    let shared = RowCoordinate::pair(0, 0, 1, 0, 0);
    let a = node.retained.insert_row(shared, 1).unwrap();
    let b = node
        .retained
        .insert_row(RowCoordinate::single(0, 0, 1), 2)
        .unwrap();
    let c = node
        .retained
        .insert_row(RowCoordinate::single(1, 0, 1), 3)
        .unwrap();
    let d = node
        .retained
        .insert_row(RowCoordinate::single(1, 1, 0), 4)
        .unwrap();
    let original = node.retained.by_owner[&shared.primary_owner].as_ptr();
    let mut removed = Vec::new();
    node.retract(&vec![1, 2], 0, 0, &mut removed, &mut Vec::new());
    assert_eq!(removed, [a, b, c]);
    assert_eq!(removed.as_ptr(), original);
    assert_eq!(node.handles(), [d]);
    assert_eq!(node.retained.by_owner.len(), 1);
}
