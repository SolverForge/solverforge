// Only assigned rows can have keys. One discriminant covers both optional
// keys and the value without reserving any valid index as a sentinel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Empty,
    Value(usize),
    Capacity(usize, usize),
    Sequence(usize, usize),
    Both(usize, usize, usize),
}

impl Row {
    pub(super) fn new(
        value: Option<usize>,
        capacity: Option<usize>,
        sequence: Option<usize>,
    ) -> Self {
        match (value, capacity, sequence) {
            (None, _, _) => Self::Empty,
            (Some(v), None, None) => Self::Value(v),
            (Some(v), Some(c), None) => Self::Capacity(v, c),
            (Some(v), None, Some(s)) => Self::Sequence(v, s),
            (Some(v), Some(c), Some(s)) => Self::Both(v, c, s),
        }
    }

    pub(super) fn value(self) -> Option<usize> {
        match self {
            Self::Empty => None,
            Self::Value(v) | Self::Capacity(v, _) | Self::Sequence(v, _) | Self::Both(v, _, _) => {
                Some(v)
            }
        }
    }

    pub(super) fn capacity(self) -> Option<usize> {
        match self {
            Self::Capacity(_, c) | Self::Both(_, c, _) => Some(c),
            _ => None,
        }
    }

    pub(super) fn sequence(self) -> Option<usize> {
        match self {
            Self::Sequence(_, s) | Self::Both(_, _, s) => Some(s),
            _ => None,
        }
    }
}
