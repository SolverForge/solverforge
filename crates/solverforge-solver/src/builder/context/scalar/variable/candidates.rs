use super::CandidateValues;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use std::ops::Range;

impl CandidateValues<'_> {
    pub(crate) fn as_range(&self) -> Option<&Range<usize>> {
        match self {
            Self::Range(range) => Some(range),
            Self::Slice(_) => None,
        }
    }

    pub(crate) fn as_slice(&self) -> Option<&[usize]> {
        match self {
            Self::Slice(values) => Some(values),
            Self::Range(_) => None,
        }
    }

    pub(crate) fn contains_observed(
        &self,
        value: usize,
        mut stopped: impl FnMut() -> bool,
    ) -> Option<bool> {
        match self {
            Self::Range(range) => Some(range.contains(&value)),
            Self::Slice(values) => {
                for (i, chunk) in values.chunks(GENERATION_POLL_INTERVAL).enumerate() {
                    if i != 0 && stopped() {
                        return None;
                    }
                    if chunk.contains(&value) {
                        return Some(true);
                    }
                }
                Some(false)
            }
        }
    }
}

impl Iterator for CandidateValues<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Range(range) => range.next(),
            Self::Slice(values) => {
                let (&value, rest) = values.split_first()?;
                *values = rest;
                Some(value)
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = match self {
            Self::Range(range) => range.len(),
            Self::Slice(values) => values.len(),
        };
        (len, Some(len))
    }
}

impl ExactSizeIterator for CandidateValues<'_> {}

#[cfg(test)]
mod tests;
