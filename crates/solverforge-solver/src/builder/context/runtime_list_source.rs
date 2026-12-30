//! Per-run declared-list source binding shared by canonical construction.
//!
//! A compiled graph owns only structural slot metadata. The declared element
//! stream belongs to the imported solution for one solve, so this binder
//! freezes it once and resolves every assigned value by its stable source key.
//! Construction kernels therefore never need payload equality or hash scans.

use super::list_access::ListAccess;
use std::collections::HashMap;

#[cfg(test)]
mod tests;

/// The source-stream operations required by a construction binder.
///
/// `ListAccess` implements this automatically. The public Clarke-Wright
/// adapter also implements it directly, which keeps its established function
/// pointer constructor on the same source-key protocol as compiled slots.
pub(crate) trait ListSourceAccess<S> {
    type Element: Send + Sync + 'static;

    fn element_count(&self, solution: &S) -> usize;
    fn index_to_element(&self, solution: &S, source_index: usize) -> Option<Self::Element>;
    fn element_source_key(&self, solution: &S, element: &Self::Element) -> usize;
    fn assigned_elements(&self, solution: &S) -> Vec<Self::Element>;
}

/// The current-assignment half of a previously bound list source.
///
/// This deliberately omits declaration enumeration. A construction phase that
/// already owns a `RuntimeListSourceIndex` may refresh its unassigned stream
/// after an earlier phase has committed work, without invoking `element_count`
/// or `index_to_element` again.
pub(crate) trait AssignedListSourceAccess<S> {
    type Element: Send + Sync + 'static;

    fn element_source_key(&self, solution: &S, element: &Self::Element) -> usize;
    fn assigned_elements(&self, solution: &S) -> Vec<Self::Element>;
}

impl<S, A> AssignedListSourceAccess<S> for A
where
    A: ListSourceAccess<S>,
{
    type Element = A::Element;

    fn element_source_key(&self, solution: &S, element: &Self::Element) -> usize {
        ListSourceAccess::element_source_key(self, solution, element)
    }

    fn assigned_elements(&self, solution: &S) -> Vec<Self::Element> {
        ListSourceAccess::assigned_elements(self, solution)
    }
}

impl<S, A> ListSourceAccess<S> for A
where
    A: ListAccess<S>,
{
    type Element = A::Element;

    fn element_count(&self, solution: &S) -> usize {
        ListAccess::element_count(self, solution)
    }

    fn index_to_element(&self, solution: &S, source_index: usize) -> Option<Self::Element> {
        ListAccess::index_to_element(self, solution, source_index)
    }

    fn element_source_key(&self, solution: &S, element: &Self::Element) -> usize {
        ListAccess::element_source_key(self, solution, element)
    }

    fn assigned_elements(&self, solution: &S) -> Vec<Self::Element> {
        ListAccess::assigned_elements(self, solution)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ListConstructionKernelError {
    MissingDeclaredElement {
        source_index: usize,
    },
    DuplicateDeclaredElement {
        first_source_index: usize,
        duplicate_source_index: usize,
    },
    AssignedElementNotDeclared {
        assigned_occurrence: usize,
    },
    DuplicateAssignedElement {
        source_index: usize,
        first_assigned_occurrence: usize,
        duplicate_assigned_occurrence: usize,
    },
}

/// Stable source keys and transferable declaration payloads for one solve.
///
/// It deliberately is not held in a compiled graph: values may change between
/// imported solutions, while the graph remains reusable. A vacant entry is
/// owned by a trial or committed route; source identity survives the transfer.
#[derive(Debug)]
pub(crate) struct RuntimeListSourceIndex<E> {
    // Keys before the first non-identity declaration are their own indexes.
    identity_prefix: usize,
    source_index_by_key: HashMap<usize, usize>,
    elements: Vec<Option<E>>,
}

/// The fully validated declared stream for one construction invocation.
///
/// Binding validates both declarations and the current assigned values before
/// phase work begins. A prepared runtime request can therefore surface a
/// typed bind failure before it creates a `Phase` or publishes progress.
pub(crate) struct RuntimeListSourceBinding<E> {
    source_index: RuntimeListSourceIndex<E>,
    initial_unassigned: Vec<usize>,
}

impl<E> RuntimeListSourceBinding<E> {
    #[cfg(test)]
    /// Consumes this validation result and retains the frozen declaration
    /// index. Callers that do not execute immediately intentionally discard
    /// the initial unassigned snapshot and refresh from the cached index.
    pub(crate) fn into_source_index(self) -> RuntimeListSourceIndex<E> {
        self.source_index
    }

    /// Consumes the validation result without repeating current-assignment
    /// resolution at the first reached prepared boundary.
    pub(crate) fn into_parts(self) -> (RuntimeListSourceIndex<E>, Vec<usize>) {
        (self.source_index, self.initial_unassigned)
    }
}

impl<E> RuntimeListSourceIndex<E> {
    pub(crate) fn bind<S, A>(access: &A, solution: &S) -> Result<Self, ListConstructionKernelError>
    where
        A: ListSourceAccess<S, Element = E>,
    {
        let source_count = access.element_count(solution);
        let mut identity_prefix = 0;
        let mut source_index_by_key = HashMap::new();
        let mut elements = Vec::with_capacity(source_count);
        for source_index in 0..source_count {
            let element = access
                .index_to_element(solution, source_index)
                .ok_or(ListConstructionKernelError::MissingDeclaredElement { source_index })?;
            let key = access.element_source_key(solution, &element);
            let duplicate = if key < identity_prefix {
                Some(key)
            } else if key == source_index && source_index == identity_prefix {
                identity_prefix += 1;
                None
            } else {
                if source_index == identity_prefix {
                    source_index_by_key.reserve(source_count - identity_prefix);
                }
                source_index_by_key.insert(key, source_index)
            };
            if let Some(first_source_index) = duplicate {
                return Err(ListConstructionKernelError::DuplicateDeclaredElement {
                    first_source_index,
                    duplicate_source_index: source_index,
                });
            }
            elements.push(Some(element));
        }
        Ok(Self {
            identity_prefix,
            source_index_by_key,
            elements,
        })
    }

    pub(crate) fn source_index_for_key(&self, key: usize) -> Option<usize> {
        if key < self.identity_prefix {
            Some(key)
        } else {
            self.source_index_by_key.get(&key).copied()
        }
    }

    #[cfg(test)]
    pub(crate) fn hashed_key_capacity(&self) -> usize {
        self.source_index_by_key.capacity()
    }

    pub(crate) fn source_count(&self) -> usize {
        self.elements.len()
    }

    pub(crate) fn entries<'a>(
        &'a self,
        indices: &'a [usize],
    ) -> impl ExactSizeIterator<Item = SourceElement<'a, E>> {
        indices.iter().map(|&source_index| SourceElement {
            source_index,
            element: self.element(source_index),
        })
    }

    pub(crate) fn element(&self, source_index: usize) -> &E {
        self.elements[source_index]
            .as_ref()
            .expect("source payload already transferred")
    }

    pub(crate) fn take(&mut self, source_index: usize) -> E {
        self.elements[source_index]
            .take()
            .expect("source payload already transferred")
    }

    pub(crate) fn put(&mut self, source_index: usize, element: E) {
        assert!(
            self.elements[source_index].is_none(),
            "source payload returned twice"
        );
        self.elements[source_index] = Some(element);
    }
}

/// One unassigned declaration, addressed solely by its frozen source index.
pub(crate) struct SourceElement<'a, E> {
    pub(crate) source_index: usize,
    pub(crate) element: &'a E,
}

/// Resolves current assignments against a frozen declaration binding.
///
/// This function never reads `element_count` or `index_to_element`. It derives
/// remaining entries from the immutable source index plus the solution's
/// current assigned values, so multiple configured construction phases can
/// share one declaration snapshot without reinserting stale work.
pub(crate) fn unassigned_from_current_assignment<S, A>(
    access: &A,
    source_index: &RuntimeListSourceIndex<A::Element>,
    solution: &S,
) -> Result<Vec<usize>, ListConstructionKernelError>
where
    A: AssignedListSourceAccess<S>,
{
    let indices = access.assigned_elements(solution).into_iter().map(|value| {
        source_index.source_index_for_key(access.element_source_key(solution, &value))
    });
    RuntimeListSourceIndex::<A::Element>::resolve(source_index.source_count(), indices)
}

impl<E> RuntimeListSourceIndex<E> {
    /// Reuse values already supplied by the assignment reader for metadata on
    /// committed rows. Only an external removal can leave an unassigned hole.
    /// In that case recover only the withdrawn payload, validating its frozen
    /// key and checking bounds before calling an infallible static reader.
    pub(crate) fn refresh<S, A: ListSourceAccess<S, Element = E>>(
        &mut self,
        access: &A,
        solution: &S,
    ) -> Result<Vec<usize>, ListConstructionKernelError> {
        let count = self.source_count();
        let assigned = access.assigned_elements(solution).into_iter().map(|value| {
            let key = access.element_source_key(solution, &value);
            let index = self.source_index_for_key(key)?;
            self.elements[index].get_or_insert(value);
            Some(index)
        });
        let unassigned = Self::resolve(count, assigned)?;
        let mut declaration_count = None;
        for &source_index in &unassigned {
            if self.elements[source_index].is_none() {
                if source_index
                    >= *declaration_count.get_or_insert_with(|| access.element_count(solution))
                {
                    return Err(ListConstructionKernelError::MissingDeclaredElement {
                        source_index,
                    });
                }
                let value = access
                    .index_to_element(solution, source_index)
                    .filter(|value| {
                        self.source_index_for_key(access.element_source_key(solution, value))
                            == Some(source_index)
                    })
                    .ok_or(ListConstructionKernelError::MissingDeclaredElement { source_index })?;
                self.put(source_index, value);
            }
        }
        Ok(unassigned)
    }

    /// Count without taking back committed payloads or materializing pending work.
    pub(crate) fn unassigned_count_from_keys(
        &self,
        keys: impl IntoIterator<Item = usize>,
    ) -> Result<usize, ListConstructionKernelError> {
        let indices = keys.into_iter().map(|key| self.source_index_for_key(key));
        let (_, assigned) = Self::validate(self.source_count(), indices)?;
        Ok(self.source_count() - assigned)
    }

    fn validate(
        count: usize,
        indices: impl Iterator<Item = Option<usize>>,
    ) -> Result<(Vec<usize>, usize), ListConstructionKernelError> {
        let mut first_assigned_occurrence = vec![usize::MAX; count];
        let mut assigned = 0;
        for (assigned_occurrence, index) in indices.enumerate() {
            let Some(resolved_source_index) = index else {
                return Err(ListConstructionKernelError::AssignedElementNotDeclared {
                    assigned_occurrence,
                });
            };
            if first_assigned_occurrence[resolved_source_index] != usize::MAX {
                return Err(ListConstructionKernelError::DuplicateAssignedElement {
                    source_index: resolved_source_index,
                    first_assigned_occurrence: first_assigned_occurrence[resolved_source_index],
                    duplicate_assigned_occurrence: assigned_occurrence,
                });
            }
            first_assigned_occurrence[resolved_source_index] = assigned_occurrence;
            assigned += 1;
        }
        Ok((first_assigned_occurrence, assigned))
    }

    fn resolve(
        count: usize,
        indices: impl Iterator<Item = Option<usize>>,
    ) -> Result<Vec<usize>, ListConstructionKernelError> {
        let (first_assigned_occurrence, assigned) = Self::validate(count, indices)?;
        let mut elements = Vec::with_capacity(count - assigned);
        for (declared_source_index, &occurrence) in first_assigned_occurrence.iter().enumerate() {
            if occurrence == usize::MAX {
                elements.push(declared_source_index);
            }
        }
        Ok(elements)
    }
}

/// Binds declared and assigned source state together before phase execution.
pub(crate) fn bind_runtime_list_source<S, A>(
    access: &A,
    solution: &S,
) -> Result<RuntimeListSourceBinding<A::Element>, ListConstructionKernelError>
where
    A: ListSourceAccess<S>,
{
    let source_index = RuntimeListSourceIndex::bind(access, solution)?;
    let initial_unassigned = unassigned_from_current_assignment(access, &source_index, solution)?;
    Ok(RuntimeListSourceBinding {
        source_index,
        initial_unassigned,
    })
}
