//! Descriptor-bound runtime-model resolution and provider-registry freezing.

use std::collections::{BTreeMap, HashSet};

use solverforge_core::domain::SolutionDescriptor;

use super::{ConflictRepair, ProviderStorage, RuntimeModel, VariableSlot};

impl<S: 'static, V, DM, IDM> ProviderStorage<S, V, DM, IDM> {
    pub(crate) fn freeze(&mut self, repairs: &[ConflictRepair<S>]) -> Result<(), String> {
        self.registry
            .freeze(&self.variables, &self.scalar_groups, repairs)
    }
}

impl<S, V, DM, IDM> RuntimeModel<S, V, DM, IDM> {
    /// Resolves every dynamic variable and dynamic scalar-group member against
    /// `descriptor`, freezes the host provider registry against the resolved
    /// slots and binds scalar-group construction slots.
    ///
    /// # Errors
    ///
    /// Returns a message when a dynamic slot or group does not resolve or a
    /// scalar group is registered twice.
    pub fn resolve_dynamic_descriptor_indexes(
        mut self,
        descriptor: &SolutionDescriptor,
    ) -> Result<Self, String>
    where
        S: 'static,
    {
        for variable in &mut self.providers.variables {
            match variable {
                VariableSlot::DynamicScalar(slot) => slot.resolve_descriptor_index(descriptor)?,
                VariableSlot::DynamicList(slot) => slot.resolve_descriptor_index(descriptor)?,
                VariableSlot::Scalar(_) | VariableSlot::List(_) => {}
            }
        }
        self.canonicalize_dynamic_scalar_groups()?;
        if !self.providers.registry.is_empty()
            || !self.conflict_repairs.is_empty()
            || self
                .providers
                .scalar_groups
                .iter()
                .any(|group| group.assignment().is_none())
        {
            self.providers.freeze(&self.conflict_repairs)?;
        }
        self.bind_scalar_group_construction_slots(descriptor)?;
        Ok(self)
    }

    /// Checks that every dynamic slot and dynamic scalar-group member was
    /// resolved.
    ///
    /// # Panics
    ///
    /// Panics on the first unresolved slot or member.
    pub fn assert_dynamic_descriptor_indexes_resolved(&self) {
        for variable in &self.providers.variables {
            match variable {
                VariableSlot::DynamicScalar(slot) => {
                    let _ = slot.descriptor_index();
                    let _ = slot.descriptor_variable_index();
                }
                VariableSlot::DynamicList(slot) => {
                    let _ = slot.descriptor_index();
                    let _ = slot.descriptor_variable_index();
                }
                VariableSlot::Scalar(_) | VariableSlot::List(_) => {}
            }
        }
        for group in &self.providers.scalar_groups {
            for member in group.members() {
                if member.is_dynamic() {
                    let _ = member.dynamic_identity();
                    assert_ne!(
                        member.descriptor_index,
                        usize::MAX,
                        "dynamic scalar group `{}` has an unresolved target descriptor",
                        group.group_name
                    );
                    assert_ne!(
                        member.variable_index,
                        usize::MAX,
                        "dynamic scalar group `{}` has an unresolved target variable",
                        group.group_name
                    );
                }
            }
        }
    }
    fn canonicalize_dynamic_scalar_groups(&mut self) -> Result<(), String> {
        let mut group_names = HashSet::new();
        let mut assignment_targets = HashSet::new();
        for group in &mut self.providers.scalar_groups {
            if !group_names.insert(group.group_name) {
                return Err(format!(
                    "scalar group `{}` is registered more than once",
                    group.group_name
                ));
            }
            let group_name = group.group_name;
            for member in group.members_mut() {
                let Some(identity) = member.dynamic_identity() else {
                    continue;
                };
                let slot = self
                    .providers
                    .variables
                    .iter()
                    .find_map(|variable| match variable {
                        VariableSlot::DynamicScalar(slot)
                            if (slot.entity, slot.variable) == identity =>
                        {
                            Some(slot)
                        }
                        _ => None,
                    });
                let slot = slot.ok_or_else(|| {
                    format!(
                        "dynamic scalar group `{}` targets unregistered scalar variable {}.{}",
                        group_name, member.entity_type_name, member.variable_name
                    )
                })?;
                member.canonicalize_dynamic_slot(slot.clone())?;
            }
            if let Some(assignment) = group.assignment() {
                let target = assignment.target();
                if !assignment_targets.insert((target.descriptor_index, target.variable_index)) {
                    return Err(format!(
                        "assignment scalar target {}.{} is owned by more than one scalar group",
                        target.entity_type_name, target.variable_name
                    ));
                }
            }
        }
        Ok(())
    }

    fn bind_scalar_group_construction_slots(
        &mut self,
        descriptor: &SolutionDescriptor,
    ) -> Result<(), String> {
        if self.providers.scalar_groups.is_empty() {
            return Ok(());
        }
        // collect_bindings numbers typed scalars densely within each descriptor.
        // Group construction needs only those spans, not the value ranges or hooks.
        let mut typed_count = 0;
        let typed_spans = descriptor
            .entity_descriptors
            .iter()
            .map(|entity| {
                let start = typed_count;
                typed_count += entity
                    .genuine_variable_descriptors()
                    .filter(|variable| {
                        variable.usize_getter.is_some() && variable.usize_setter.is_some()
                    })
                    .count();
                start..typed_count
            })
            .collect::<Vec<_>>();
        let mut next_dynamic_binding_index = self.providers.variables.len().max(typed_count);
        let mut dynamic_binding_indexes = BTreeMap::new();

        for group in &mut self.providers.scalar_groups {
            let group_name = group.group_name;
            for member in group.members_mut() {
                let binding_index = if let Some(identity) = member.dynamic_identity() {
                    *dynamic_binding_indexes.entry(identity).or_insert_with(|| {
                        let binding_index = next_dynamic_binding_index;
                        next_dynamic_binding_index = next_dynamic_binding_index
                            .checked_add(1)
                            .expect("dynamic scalar group construction slot index overflow");
                        binding_index
                    })
                } else {
                    typed_spans
                        .get(member.descriptor_index)
                        .filter(|span| member.variable_index < span.len())
                        .map(|span| span.start + member.variable_index)
                        .ok_or_else(|| {
                            format!(
                                "scalar group `{}` target {}.{} has no descriptor construction binding",
                                group_name, member.entity_type_name, member.variable_name
                            )
                        })?
                };
                member.set_construction_binding_index(binding_index);
            }
        }

        Ok(())
    }
}
