use std::fmt::{self, Debug};
use std::ops::Deref;

use crate::phase::construction::ConstructionSlotId;

#[derive(Clone, Debug)]
pub(crate) struct VariableBinding {
    pub(crate) binding_index: usize,
    pub(crate) descriptor_index: usize,
    pub(crate) variable_index: usize,
}

impl VariableBinding {
    pub(crate) fn slot_id(&self, entity_index: usize) -> ConstructionSlotId {
        ConstructionSlotId::new(self.binding_index, entity_index)
    }
}

pub(crate) struct ResolvedVariableBinding<S> {
    binding: VariableBinding,
    _phantom: std::marker::PhantomData<fn() -> S>,
}

impl<S> Clone for ResolvedVariableBinding<S> {
    fn clone(&self) -> Self {
        Self {
            binding: self.binding.clone(),
            _phantom: std::marker::PhantomData,
        }
    }
}

impl<S> Debug for ResolvedVariableBinding<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedVariableBinding")
            .field("binding", &self.binding)
            .finish()
    }
}

impl<S> Deref for ResolvedVariableBinding<S> {
    type Target = VariableBinding;

    fn deref(&self) -> &Self::Target {
        &self.binding
    }
}

impl<S> ResolvedVariableBinding<S> {
    pub(crate) fn new(binding: VariableBinding) -> Self {
        Self {
            binding,
            _phantom: std::marker::PhantomData,
        }
    }
}
