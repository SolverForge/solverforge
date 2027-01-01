use crate::builder::context::ProviderStorage;
use crate::phase::localsearch::CursorResources;
use crate::runtime::compiler::RepairDeclarations;
use crate::stats::PhaseStats;

use super::{ProviderExecutionState, ProviderPhase};

impl<S, V, DM, IDM> ProviderPhase<'_, S, V, DM, IDM> {
    pub(crate) fn reborrow(&mut self) -> ProviderPhase<'_, S, V, DM, IDM> {
        self.state.bind(self.providers, self.declarations)
    }
}

impl ProviderExecutionState {
    pub(crate) fn bind<'a, S, V, DM, IDM>(
        &'a mut self,
        providers: &'a ProviderStorage<S, V, DM, IDM>,
        declarations: RepairDeclarations<'a>,
    ) -> ProviderPhase<'a, S, V, DM, IDM> {
        ProviderPhase {
            providers,
            state: self,
            declarations,
        }
    }
}

impl<S, V, DM: Sync, IDM: Sync> CursorResources for ProviderPhase<'_, S, V, DM, IDM> {
    fn flush_step_telemetry(&mut self, stats: &mut PhaseStats) {
        self.state.conflict_repair.flush_into(stats);
    }
}
